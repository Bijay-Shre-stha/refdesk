// Google Analytics, through Google Tag Manager, loads only after the visitor accepts.
// Runs right after <body> opens, so the banner is there from the first paint and nothing jumps.
(() => {
  const KEY = 'refdesk-analytics';

  // Blocked storage reads as no choice, so nothing loads.
  const stored = () => { try { return localStorage.getItem(KEY); } catch { return null; } };

  function load() {
    window.dataLayer = window.dataLayer || [];
    function gtag() { dataLayer.push(arguments); }
    // Consent defaults have to be in the queue before the container starts.
    gtag('consent', 'default', {
      analytics_storage: 'granted',
      ad_storage: 'denied',
      ad_user_data: 'denied',
      ad_personalization: 'denied',
    });
    dataLayer.push({ 'gtm.start': new Date().getTime(), event: 'gtm.js' });
    const script = document.createElement('script');
    script.async = true;
    script.src = 'https://www.googletagmanager.com/gtm.js?id=GTM-5SD74G4C';
    document.head.append(script);
  }

  // Analytics sets _ga and _ga_<id> on path / and the widest domain the browser allows.
  function clearCookies() {
    const labels = location.hostname.split('.');
    const domains = ['', ...labels.map((_, i) => `; domain=${labels.slice(i).join('.')}`)];
    for (const cookie of document.cookie.split('; ')) {
      const name = cookie.split('=')[0];
      if (name !== '_ga' && !name.startsWith('_ga_')) continue;
      for (const domain of domains) document.cookie = `${name}=; max-age=0; path=/${domain}`;
    }
  }

  const banner = document.createElement('section');
  banner.className = 'consent';
  banner.tabIndex = -1;
  banner.setAttribute('aria-label', 'Cookie choice');
  banner.innerHTML = `<div class="wrap">
    <p>This website would like to use Google Analytics, loaded with Google Tag Manager, to count visits and see which pages are read. It sets cookies. Nothing loads from Google unless you accept.</p>
    <p class="choice"><button class="btn" type="button" value="accepted">Accept</button> <button class="btn" type="button" value="declined">Decline</button></p>
  </div>`;

  let loaded = false;
  if (stored() === 'accepted') { loaded = true; load(); }
  else {
    // Also catches cookies the old page wrote while it was closing.
    clearCookies();
    if (stored() !== 'declined') document.currentScript.after(banner);
  }

  document.addEventListener('DOMContentLoaded', () => {
    const settings = document.getElementById('cookie-settings');
    const status = document.getElementById('cookie-status');
    const footer = settings.closest('footer');
    const expanded = () => settings.setAttribute('aria-expanded', footer.contains(banner));
    settings.hidden = false;
    expanded();
    // Turning Analytics off reloads the page: say so, and go back to where the visitor was.
    try {
      if (sessionStorage.getItem(KEY)) {
        sessionStorage.removeItem(KEY);
        settings.focus();
        setTimeout(() => { status.textContent = 'Google Analytics is off.'; }, 100);
      }
    } catch { /* storage blocked: nothing was saved */ }

    settings.addEventListener('click', () => {
      if (footer.contains(banner)) banner.remove();
      else {
        status.textContent = '';
        settings.closest('p').after(banner);
        banner.focus();
      }
      expanded();
    });

    banner.addEventListener('click', ({ target }) => {
      const choice = target.closest('button')?.value;
      if (!choice) return;
      const inFooter = footer.contains(banner);
      try { localStorage.setItem(KEY, choice); } catch { /* asked again on the next page */ }
      if (choice === 'declined') {
        clearCookies();
        // A running container can't be unloaded, so start the page again without it.
        if (loaded) {
          try { sessionStorage.setItem(KEY, 'off'); } catch { /* only the message is lost */ }
          return location.reload();
        }
      } else if (!loaded) {
        loaded = true;
        load();
      }
      banner.remove();
      expanded();
      status.textContent = choice === 'accepted' ? 'Google Analytics is on.' : 'Google Analytics is off.';
      // Keep the keyboard position where the banner was.
      (inFooter ? settings : document.querySelector('.brand')).focus({ preventScroll: true });
    });
  });
})();
