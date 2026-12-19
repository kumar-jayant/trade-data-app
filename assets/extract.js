(function () {
  // Reads the results table: every column, including the ones hidden on screen.
  var v = document.querySelector('.layui-table-view[lay-id="transactionDataTable"]');
  if (!v) { return JSON.stringify({ headers: [], rows: [] }); }
  var headers = [];
  v.querySelectorAll('.layui-table-box > .layui-table-header th[data-field]').forEach(function (th) {
    if (th.classList.contains('layui-table-col-special')) { return; }
    headers.push(th.getAttribute('data-field'));
  });
  var rows = [];
  v.querySelectorAll('.layui-table-box > .layui-table-main tbody tr').forEach(function (tr) {
    var map = {};
    Array.prototype.forEach.call(tr.children, function (td) {
      var f = td.getAttribute('data-field');
      if (f !== null) { map[f] = (td.textContent || '').replace(/\s+/g, ' ').trim(); }
    });
    rows.push(headers.map(function (h) { return map[h] === undefined ? '' : map[h]; }));
  });
  return JSON.stringify({ headers: headers, rows: rows });
})()
