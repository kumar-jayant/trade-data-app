async function (P) {
  // Fills the website's QUICK search form and presses Search.
  // P = { trade_type, product, hs_code, importer, exporter, importer_country, exporter_country, date_from, date_to }
  // If the website changes its form, edit this file: a copy named fill.js in the app's data
  // folder (Settings -> "Open data folder") overrides this built-in one.
  var log = [];
  function L(m) { log.push(m); }
  try {
    var tab = document.querySelector('li.searchForm[data-source-value="' + P.trade_type + '"] a');
    if (tab) { if (!tab.classList.contains('active')) { tab.click(); } L('tab: ' + P.trade_type); }
    else { throw new Error('Import/Export tab not found'); }
    function selected() {
      var active = document.querySelector('li.searchForm a.active, li.searchForm.active a');
      return active && active.closest('li').getAttribute('data-source-value') === P.trade_type;
    }
    for (var delay = 0; delay < 20 && !selected(); delay++) {
      await new Promise(function (resolve) { setTimeout(resolve, 100); });
    }
    if (!selected()) { throw new Error('Cannot verify the ' + P.trade_type + ' tab'); }

    var mode = document.getElementById('search_mode');
    if (mode && mode.value !== 'quick') {
      var sw = document.getElementById('switch_search_form');
      if (sw) { sw.click(); L('switched to quick search'); }
    }

    var root = document.getElementById('form_search_quick') || document;
    var hasTE = !!(window.jQuery && jQuery.fn && jQuery.fn.tagEditor);

    function setTags(name, text) {
      var ta = root.querySelector('[name="' + name + '"]');
      if (!ta) { L('WARN: field not found: ' + name); return; }
      var terms = (text || '').split(',').map(function (s) { return s.trim(); }).filter(Boolean);
      var te = hasTE && jQuery(ta).data('tag-editor');
      try {
        if (te) {
          var cur = jQuery(ta).tagEditor('getTags')[0].tags.slice();
          cur.forEach(function (t) { jQuery(ta).tagEditor('removeTag', t); });
        }
      } catch (e) { L('tag clear: ' + e); }
      if (!terms.length) { if (!te) { ta.value = ''; } return; }
      try {
        if (te) { terms.forEach(function (t) { jQuery(ta).tagEditor('addTag', t); }); }
      } catch (e) { L('tag add: ' + e); }
      if (!ta.value) { ta.value = terms.join(','); }
      L(name + ' = ' + terms.join(', '));
    }

    function setValue(name, v) {
      var el = root.querySelector('[name="' + name + '"]');
      if (!el) { L('WARN: field not found: ' + name); return; }
      if (v) {
        el.value = v;
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        L(name + ' = ' + v);
      }
    }

    function setLocation(name, country) {
      var hid = root.querySelector('[name="' + name + '"]');
      if (!hid) { L('WARN: field not found: ' + name); return; }
      var group = hid.closest('.form-group') || root;
      group.querySelectorAll('.dropdown-selected .del').forEach(function (d) { try { d.click(); } catch (e) {} });
      hid.value = '';
      if (!country) { return; }
      var q = country.toLowerCase();
      var best = null;
      [group, root].forEach(function (scope) {
        if (best) { return; }
        var opts = scope.querySelectorAll('select[multiple] option');
        opts.forEach(function (o) { if (!best && o.textContent.toLowerCase() === q) { best = o; } });
        opts.forEach(function (o) { if (!best && o.textContent.toLowerCase().indexOf(q) === 0) { best = o; } });
        opts.forEach(function (o) { if (!best && o.textContent.toLowerCase().indexOf(q) >= 0) { best = o; } });
      });
      if (best) { hid.value = best.value; L(name + ' = ' + best.textContent + ' (id ' + best.value + ')'); }
      else { L('WARN: country not found in the list: ' + country); }
    }

    setTags('search[quick][product_term]', P.product);
    setTags('search[quick][importer]', P.importer);
    setTags('search[quick][exporter]', P.exporter);

    // HS codes: type them into the visible box (Enter adds a tag) and also fill the hidden field
    var codes = (P.hs_code || '').split(',').map(function (s) { return s.trim(); }).filter(Boolean);
    var hid = document.getElementById('quick_hs_code');
    if (hid) { hid.value = ''; }
    var vis = document.getElementById('inputField_quick_hs_code');
    if (codes.length) {
      if (vis) {
        codes.forEach(function (c) {
          vis.value = c;
          ['keydown', 'keyup'].forEach(function (t) {
            vis.dispatchEvent(new KeyboardEvent(t, { key: 'Enter', keyCode: 13, which: 13, bubbles: true }));
          });
        });
      }
      if (hid && !hid.value) { hid.value = codes.join(','); }
      L('hs code = ' + codes.join(', '));
    }

    setValue('search[quick][date_range][from]', P.date_from);
    setValue('search[quick][date_range][to]', P.date_to);
    setLocation('search[quick][importer_location]', P.importer_country);
    setLocation('search[quick][exporter_location]', P.exporter_country);

    var btn = document.querySelector('#form_search button.search-btn') || document.querySelector('button.search-btn');
    if (!btn) { L('ERROR: search button not found'); return JSON.stringify({ ok: false, log: log }); }
    await new Promise(function (resolve) { setTimeout(resolve, 300); });
    if (!selected()) { throw new Error('Search tab changed'); }
    btn.click();
    L('search submitted');
    return JSON.stringify({ ok: true, log: log });
  } catch (e) {
    L('ERROR: ' + e);
    return JSON.stringify({ ok: false, log: log });
  }
}
