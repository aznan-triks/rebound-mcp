/* global window */
// Runs in MAIN world on https://gemini.google.com/* at document_start.
// Extracts Gemini's WIZ CSRF token (SNlM0e) and posts it to our isolated content script
// using namespaced message keys so it can run side-by-side with other extensions cleanly.
(function () {
  'use strict';
  if (typeof window === 'undefined') return;
  if (window.__reboundGeminiUsageMainInstalled) return;
  window.__reboundGeminiUsageMainInstalled = true;

  const ORIGIN = window.location && window.location.origin ? window.location.origin : '*';
  const INITIAL_RETRY_DELAYS_MS = [500, 2000, 5000, 12000, 25000];
  const PERIODIC_REFRESH_MS = 10 * 60 * 1000;

  function readWizToken() {
    try {
      const wiz = window.WIZ_global_data;
      if (wiz && typeof wiz.SNlM0e === 'string' && wiz.SNlM0e.trim()) {
        return wiz.SNlM0e.trim();
      }
    } catch {
      // ignore cross-realm read errors
    }
    return '';
  }

  function postToken() {
    const token = readWizToken();
    if (!token) return;
    try {
      window.postMessage({ __reboundGeminiUsageToken: 1, token }, ORIGIN);
    } catch {
      // ignore postMessage errors
    }
  }

  postToken();
  for (let i = 0; i < INITIAL_RETRY_DELAYS_MS.length; i++) {
    setTimeout(postToken, INITIAL_RETRY_DELAYS_MS[i]);
  }
  setInterval(postToken, PERIODIC_REFRESH_MS);

  window.addEventListener('message', (event) => {
    if (event.source !== window) return;
    if (event.data && event.data.__reboundGeminiUsageRefresh === 1) {
      postToken();
    }
  });
})();
