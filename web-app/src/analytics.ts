// Visitor counts on the public site (Umami, run by Ontola on its own server,
// no cookies; see /docs/privacy). Only on splitscreen.club itself, never on a
// local host, and without the query string (room codes, seat and claim links).
// Links with data-umami-event count as clicks (Download, Play in browser).
const WEBSITE = 'ef461b7c-a167-488f-aae1-9cea5661e322';
const SKIP = /^\/(admin|auth|b|app)(\/|$)/;
export function startAnalytics(): void {
  if (location.hostname !== 'splitscreen.club' || SKIP.test(location.pathname)) return;
  if (document.querySelector('script[data-website-id]')) return;
  const script = document.createElement('script');
  script.defer = true;
  script.src = 'https://stats.ontola.io/script.js';
  script.dataset.websiteId = WEBSITE;
  script.dataset.domains = 'splitscreen.club';
  script.dataset.excludeSearch = 'true';
  script.dataset.excludeHash = 'true';
  document.head.append(script);
}
