// Notifications for patients (their portal) and staff. Shows what the clinic sent and opens the page on a tap. Keeps nothing.
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
self.addEventListener('push', (e) => {
  const m = e.data ? e.data.json() : {};
  e.waitUntil(self.registration.showNotification(m.title || 'ClinicFlow', {
    body: m.body || '', icon: '/apple-touch-icon.png', data: { url: m.url || '/' },
  }));
});
self.addEventListener('notificationclick', (e) => {
  e.notification.close();
  const url = new URL(e.notification.data.url, self.location.origin).href;
  e.waitUntil(self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((all) => {
    // Staff: go to the ClinicFlow tab already open, as a second one would sign the first out.
    const staff = (u) => !/^\/(p|book|platform)(\/|$)/.test(new URL(u).pathname);
    const open = all.find((c) => c.url === url || (staff(url) && staff(c.url)));
    return open ? open.focus() : self.clients.openWindow(url);
  }));
});
