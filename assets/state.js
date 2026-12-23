(function () {
  var v = document.querySelector('.layui-table-view[lay-id="transactionDataTable"]');
  var trs = v ? v.querySelectorAll('.layui-table-box > .layui-table-main tbody tr') : [];
  var inp = document.querySelector('.layui-laypage-skip-input');
  var total = inp ? parseInt(inp.getAttribute('max') || '1', 10) : 1;
  var curEl = document.querySelector('.layui-laypage-curr em:last-child');
  var page = curEl ? parseInt(curEl.textContent, 10) : 1;
  var cap = false;
  document.querySelectorAll('[class*="captcha" i],[id*="captcha" i],iframe[src*="captcha" i],iframe[src*="challenges.cloudflare.com"]').forEach(function (e) {
    if (e.closest('.grecaptcha-badge,[aria-hidden="true"]')) return;
    var r=e.getBoundingClientRect();
    if (!visible(e) || r.width<50 || r.height<40 || r.bottom<=0 || r.right<=0 || r.top>=innerHeight || r.left>=innerWidth) return;
    for(var node=e;node;node=node.parentElement) if(getComputedStyle(node).opacity==='0') return;
    var controls='iframe,canvas,input:not([type="hidden"]),[role="slider"],[role="checkbox"],[role="dialog"]';
    if(e.matches(controls) || Array.from(e.querySelectorAll(controls)).some(visible) ||
       /verify (you|that)|complete the captcha|slide to verify|安全验证|滑动验证/i.test(e.innerText||'')) cap=true;
  });
  function visible(e) {
    return e && e.getClientRects().length > 0 && getComputedStyle(e).visibility !== 'hidden';
  }
  var empty = v && v.querySelector('.layui-none, .layui-table-none, [data-empty="true"]');
  var loading = document.querySelector('.layui-layer-loading, [aria-busy="true"], .layui-table-loading');
  var noResults = !trs.length && visible(empty) && !visible(loading) &&
    /^(no (matching )?(data|records|results|transactions)( (available|found|to display|in table))?|nothing found|暂无数据|无数据)[.!。 ]*$/i.test(empty.textContent.trim());
  var fp = '';
  if (trs.length) {
    fp = trs.length + '|' + (trs[0].textContent || '').replace(/\s+/g, ' ').slice(0, 160) + '|' +
      (trs[trs.length - 1].textContent || '').replace(/\s+/g, ' ').slice(0, 160);
  }
  return JSON.stringify({
    login: (window.appUser ? !!window.appUser.isLogin : null),
    rows: trs.length, total: isNaN(total) ? 1 : total, page: isNaN(page) ? 1 : page,
    empty: !!noResults, busy: !!visible(loading), captcha: cap, fp: fp, url: location.href
  });
})()
