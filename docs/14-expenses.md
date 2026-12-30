# 14 — Expenses module

Module key `expenses`. Money going out, so the owner sees real profit per clinic. Built as step 2 of doc 13 §9.

Built 2026-12-29: Expenses, Monthly bills and Settings in the Money group of the menu.

## 0. What existed before (checked in the code, 2026-12-26)

- **Petty cash only:** the Drawer page writes category, amount and note to `expenses`, from the person's open drawer.
- Rent and other bank payments can only be written as an account move with a note (Drawer › Accounts). They have no
  category, and no report shows them as expenses.
- No bill photo, monthly bills, unpaid bills, approval or profit view. The `expenses` module switch does nothing yet.

## 1. What it covers

- **Add expense:** date, clinic, category, paid to, amount, GST (optional), paid from (cash or bank account), note,
  **photo of the bill** (storage router, doc 04).
- **Categories** (editable): rent, electricity, water, internet, salaries (filled by doc 13), consumables, lab reagents,
  film and contrast, repairs and AMC, cleaning, printing, marketing, software, bank charges, other.
- **Paid now or to pay:** an unpaid bill has a due date and shows in *To pay* until **Mark paid**.
- **Monthly bills** (rent, internet, AMC) are made each month as *to pay*.
- **Approval** (optional): above an amount the owner sets, it waits for an administrator.
- **Paid to:** a simple list of names with what is owed. Pharmacy suppliers stay in Pharmacy.
- Petty cash stays in the Drawer exactly as it is, and shows in the same list.

## 2. Reports

- **Profit** by month and clinic: collected (bills, pharmacy, lab, scans, less refunds) − expenses − doctors' payouts −
  supplier payments. It is on money actually moved, and says so.
- By category, clinic and paid to, compared with last month; Excel for the accountant.

## 3. Permissions

`expenses.create`, `expenses.approve`, `expenses.reports`. Default: company admin, clinic admin and accountant. Petty
cash from one's own drawer keeps `payments.collect`.

## 4. Data

The existing `expenses` table is widened, not replaced:

```
expenses   + expense_date, category_id, payee_id, gst_amount, status (to_approve|to_pay|paid|cancelled), due_date,
             paid_at, attachment_id, recurring_id, source (drawer|manual|recurring|payroll), source_id
expense_categories, expense_payees, recurring_expenses
```

- Rows already there become `paid`, source `drawer`; their typed category is matched by name, else *Other*.
- **Every place that adds up `expenses` must count `paid` only:** the account balances and statement
  (`accounts.rs`, `FLOW`), the drawer sums (`cash.rs`) and the export. Otherwise an unpaid bill would lower the bank
  balance.
- Cash paid from an open drawer keeps `cash_shift_id`, so the day close still agrees.
- Doctors' payouts, supplier payments and staff advances have their own rows. They are never copied into `expenses`,
  so nothing is counted twice.
- Old account moves noted as rent are not changed by themselves; an administrator can turn one into an expense, which
  cancels the move in the same step.
