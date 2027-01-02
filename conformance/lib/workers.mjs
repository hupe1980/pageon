// A site with a service worker that answers `/made` itself.
import { html, site } from './pageon.mjs';

const WORKER = `oninstall = () => skipWaiting();
  onactivate = (e) => e.waitUntil(clients.claim());
  onfetch = (e) => { if (e.request.url.endsWith('/made')) {
    e.respondWith(new Response('<p>by the worker</p>', { headers: { 'content-type': 'text/html' } }));
  } };`;

const home = () => html('https://worker.test/', "<script>navigator.serviceWorker.register('/sw.js')</script>");
const script = () => html('https://worker.test/sw.js', WORKER, { headers: [['content-type', 'text/javascript']] });
const made = () => html('https://worker.test/made', '<p>by the site</p>');

export const workerSite = () => site([home(), home(), home(), script(), script(), script(), script(), made(), made()]);
