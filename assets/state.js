(function () {
  var v = document.querySelector('.layui-table-view[lay-id="transactionDataTable"]');
  var trs = v ? v.querySelectorAll('.layui-table-box > .layui-table-main tbody tr') : [];
  var inp = document.querySelector('.layui-laypage-skip-input');
  var total = inp ? parseInt(inp.getAttribute('max') || '1', 10) : 1;
  var curEl = document.querySelector('.layui-laypage-curr em:last-child');
  var page = curEl ? parseInt(curEl.textContent, 10) : 1;
  var cap = false;
  document.querySelectorAll('[class*="captcha"],[id*="captcha"]').forEach(function (e) {
    if (['LINK', 'SCRIPT', 'STYLE', 'META'].indexOf(e.tagName) >= 0) { return; }
    var r = e.getBoundingClientRect();
    var st = getComputedStyle(e);
    if (r.width > 50 && r.height > 50 && st.display !== 'none' && st.visibility !== 'hidden') { cap = true; }
  });
  function visible(e) {
    return e && e.getClientRects().length > 0 && getComputedStyle(e).visibility !== 'hidden';
  }
  var empty = v && v.querySelector('.layui-none, .layui-table-none, [data-empty="true"]');
  var loading = document.querySelector('.layui-layer-loading, [aria-busy="true"], .layui-table-loading');
  var noResults = !trs.length && visible(empty) && !visible(loading) &&
    /^(no (matching )?(data|records|results)( (available|found|to display))?|nothing found|暂无数据|无数据)[.!。 ]*$/i.test(empty.textContent.trim());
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
