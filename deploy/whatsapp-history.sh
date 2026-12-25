#!/usr/bin/env bash
# Copy WhatsApp chats from today's app into a ClinicFlow 2 company (docs/21-move-to-clinic-domain.md). Run on the
# server as root:   whatsapp-history.sh <company account> [--save]
# Without --save it only tries and counts. Connect the number in ClinicFlow 2 first: only chats of numbers that are
# connected there are copied. Today's app is only read. Running it again adds what is new and changes nothing else.
# Not copied: patients, staff, templates, tokens, and picture/document files (the chat shows that one was sent).
set -euo pipefail
COMPANY="${1:-}"; MODE="${2:-}"
[[ "$COMPANY" =~ ^[a-z0-9][a-z0-9-]*$ ]] || { echo "Usage: $0 <company account> [--save]" >&2; exit 2; }
[ -z "$MODE" ] || [ "$MODE" = --save ] || { echo "Usage: $0 <company account> [--save]" >&2; exit 2; }
OLD_APP="${OLD_APP:-/var/www/clinicflow/app}"
SQL="${SQL:-sudo -u clinicflow2 psql -h /var/run/postgresql}"

place="$($SQL -AtX -v ON_ERROR_STOP=1 -d clinicflow2_control -c "SELECT coalesce(schema_name, '') FROM tenants WHERE slug = '$COMPANY'" | head -n 1)"
[ "$($SQL -AtX -d clinicflow2_control -c "SELECT count(*) FROM tenants WHERE slug = '$COMPANY'")" = 1 ] || { echo "No company '$COMPANY' in ClinicFlow 2" >&2; exit 1; }
if [ -n "$place" ]; then db=clinicflow2_shared; else db="clinicflow_t_${COMPANY//-/_}"; place=public; fi

read -r -d '' EXPORT <<'PHP' || true
$ms = fn ($t) => $t === null ? null : strtotime($t.' UTC') * 1000;
$numbers = DB::table('whatsapp_phone_numbers')->pluck('phone_number_id', 'id');
$chats = DB::table('whatsapp_conversations')->get()->map(fn ($c) => [
  'id' => $c->id, 'pn' => $numbers[$c->whatsapp_phone_number_id] ?? '', 'wa_id' => $c->wa_id, 'contact_name' => $c->contact_name,
  'state' => $c->state, 'unread' => $c->unread, 'preview' => $c->last_message_preview, 'last_message_at' => $ms($c->last_message_at),
  'last_inbound_at' => $ms($c->last_inbound_at), 'handoff_at' => $ms($c->handoff_at), 'resolved_at' => $ms($c->resolved_at),
]);
$messages = DB::table('whatsapp_messages')->orderBy('id')->get()->map(fn ($m) => [
  'id' => $m->id, 'chat' => $m->whatsapp_conversation_id, 'direction' => $m->direction,
  'source' => $m->source !== 'cloud' ? $m->source : ($m->direction === 'in' ? 'patient' : ($m->sent_by_user_id ? 'staff' : 'bot')),
  'wamid' => $m->wamid, 'type' => $m->type, 'body' => $m->body, 'payload' => $m->payload ?? '{}', 'template_name' => $m->template_name,
  'event_type' => $m->event_type, 'status' => $m->status, 'error' => $m->error, 'created_at' => $ms($m->created_at),
  'status_at' => $ms($m->status_at ?? $m->created_at),
]);
echo 'EXPORT:'.base64_encode(json_encode(['chats' => $chats, 'messages' => $messages], JSON_THROW_ON_ERROR)).PHP_EOL;
PHP

# Base64 has no quotes, so the chats cannot break out of the SQL text. Nothing is written to disk on the way.
data="$(cd "$OLD_APP" && php artisan tinker --execute="$EXPORT" | sed -n 's/^EXPORT://p')"
[[ "$data" =~ ^[A-Za-z0-9+/=]+$ ]] || { echo "Today's app gave no chats" >&2; exit 1; }
[ "$MODE" = --save ] && end=COMMIT || end=ROLLBACK

$SQL -qAtX -v ON_ERROR_STOP=1 -d "$db" <<SQL
BEGIN;
SET LOCAL search_path TO "$place", pg_temp;
CREATE TEMP TABLE old ON COMMIT DROP AS SELECT convert_from(decode('$data', 'base64'), 'UTF8')::json AS j;
CREATE TEMP TABLE chats ON COMMIT DROP AS SELECT x.*, n.id AS number_id FROM old, json_to_recordset(j->'chats') AS x(id text, pn text,
  wa_id text, contact_name text, state text, unread bigint, preview text, last_message_at bigint, last_inbound_at bigint,
  handoff_at bigint, resolved_at bigint) JOIN whatsapp_phone_numbers n ON n.phone_number_id = x.pn AND n.is_active = 1 AND n.deleted_at IS NULL;
CREATE TEMP TABLE msgs ON COMMIT DROP AS SELECT x.* FROM old, json_to_recordset(j->'messages') AS x(id text, chat text, direction text,
  source text, wamid text, type text, body text, payload text, template_name text, event_type text, status text, error text,
  created_at bigint, status_at bigint);
DO \$\$ BEGIN IF NOT EXISTS (SELECT 1 FROM chats) THEN
  RAISE EXCEPTION 'none of these numbers is connected in ClinicFlow 2 yet'; END IF; END \$\$;
WITH added AS (INSERT INTO whatsapp_conversations (id, whatsapp_phone_number_id, wa_id, contact_name, state, unread, last_message_preview,
    last_message_at, last_inbound_at, handoff_at, resolved_at, version, updated_at, updated_by_device)
  SELECT id, number_id, wa_id, contact_name, state, unread, preview, last_message_at, last_inbound_at, handoff_at, resolved_at, 1,
    (extract(epoch FROM clock_timestamp()) * 1000)::bigint << 16, 'import' FROM chats
  ON CONFLICT DO NOTHING RETURNING 1)
SELECT 'Chats: ' || (SELECT count(*) FROM chats) || ' found, ' || count(*) || ' new' FROM added;
WITH added AS (INSERT INTO whatsapp_messages (id, whatsapp_conversation_id, direction, source, wamid, type, body, payload, template_name,
    event_type, status, error, created_at, status_at, version, updated_at, updated_by_device)
  SELECT m.id, k.id, m.direction, m.source, m.wamid, m.type, m.body, m.payload, m.template_name, m.event_type, m.status, m.error,
    m.created_at, m.status_at, 1, (extract(epoch FROM clock_timestamp()) * 1000)::bigint << 16, 'import'
  FROM msgs m JOIN chats c ON c.id = m.chat JOIN whatsapp_conversations k ON k.whatsapp_phone_number_id = c.number_id AND k.wa_id = c.wa_id
  ON CONFLICT DO NOTHING RETURNING 1)
SELECT 'Messages: ' || (SELECT count(*) FROM msgs) || ' found, ' || count(*) || ' new' FROM added;
$end;
SQL
[ "$MODE" = --save ] && echo "Saved." || echo "Only tried; nothing was saved. Add --save to copy them."
