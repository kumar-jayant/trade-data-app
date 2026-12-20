// Runs inside the Gmail tab. op = "state" | "send" | "save".
// If Gmail changes its page, put a fixed copy of this file named gmail.js in the app's data folder.
(function (op) {
  function q(s) { return document.querySelector(s); }
  var body = q('div[aria-label="Message Body"]') || q('div[role="textbox"][aria-label="Message Body"]');
  var to = q('input[name="to"]') || q('textarea[name="to"]') || q('div[name="to"]');
  var toText = '';
  var chips = document.querySelectorAll('div[aria-label="To"] [email], span[email]');
  if (chips.length) { toText = chips[0].getAttribute('email'); } else if (to) { toText = to.value || to.textContent || ''; }
  var subj = q('input[name="subjectbox"]');
  var signedIn = location.hostname.indexOf('accounts.google') < 0 && location.hostname.indexOf('mail.google') >= 0;
  function sendBtn() {
    return q('div[role="button"][data-tooltip^="Send"]') || q('div[role="button"][aria-label^="Send"]');
  }
  if (op === 'state') {
    return JSON.stringify({ signed_in: signedIn, compose: !!(body && sendBtn()), to: toText, subject: subj ? subj.value : '', url: location.href });
  }
  if (op === 'send') {
    var b = sendBtn();
    if (!b) return JSON.stringify({ ok: false, why: 'Send button not found' });
    b.click();
    return JSON.stringify({ ok: true });
  }
  if (op === 'save') {
    var c = q('img[aria-label="Save & close"]') || q('[aria-label="Save & close"]');
    if (c) { c.click(); return JSON.stringify({ ok: true, via: 'save&close' }); }
    return JSON.stringify({ ok: true, via: 'autosave' });
  }
  return JSON.stringify({ ok: false, why: 'unknown op' });
})
