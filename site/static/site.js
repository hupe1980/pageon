// pageon site: theme, copy buttons, tabs, search, docs menu and TOC highlighting. No dependencies;
// Zola's elasticlunr search index loads on the first search.
(() => {
  const $ = (s, el = document) => el.querySelector(s);
  const $$ = (s, el = document) => [...el.querySelectorAll(s)];

  // Theme: follows the system until toggled; the choice is remembered.
  $('[data-theme-toggle]')?.addEventListener('click', () => {
    const root = document.documentElement;
    const dark = root.dataset.theme
      ? root.dataset.theme === 'dark'
      : matchMedia('(prefers-color-scheme: dark)').matches;
    root.dataset.theme = dark ? 'light' : 'dark';
    try { localStorage.setItem('theme', root.dataset.theme); } catch (e) {}
  });

  // Copy buttons: on the install line and on every code block.
  const copy = async (btn, text) => {
    try {
      await navigator.clipboard.writeText(text.trim());
      const label = btn.textContent;
      btn.textContent = 'Copied';
      setTimeout(() => { btn.textContent = label; }, 1400);
    } catch (e) {}
  };
  $$('[data-copy]').forEach((b) => b.addEventListener('click', () => {
    copy(b, b.closest('[data-copy-wrap]').querySelector('code').textContent);
  }));
  $$('pre > code').forEach((code) => {
    const b = document.createElement('button');
    b.className = 'copy';
    b.type = 'button';
    b.textContent = 'Copy';
    b.setAttribute('aria-label', 'Copy code');
    b.addEventListener('click', () => copy(b, code.textContent));
    code.parentElement.append(b);
  });

  // Tabs (the WAI-ARIA tabs pattern).
  $$('[data-tabs]').forEach((tabs) => {
    const list = $$('[role="tab"]', tabs);
    const select = (t) => {
      list.forEach((x) => {
        const on = x === t;
        x.setAttribute('aria-selected', on);
        x.tabIndex = on ? 0 : -1;
        document.getElementById(x.getAttribute('aria-controls')).hidden = !on;
      });
      t.focus();
    };
    list.forEach((t, i) => {
      t.addEventListener('click', () => select(t));
      t.addEventListener('keydown', (e) => {
        const next = {
          ArrowRight: list[(i + 1) % list.length],
          ArrowLeft: list[(i - 1 + list.length) % list.length],
          Home: list[0],
          End: list[list.length - 1],
        }[e.key];
        if (next instanceof HTMLElement) {
          e.preventDefault();
          select(next);
        }
      });
    });
  });

  // The docs menu on small screens.
  const menu = $('[data-menu]');
  menu?.addEventListener('click', () => {
    const open = $('#sidebar').classList.toggle('is-open');
    menu.setAttribute('aria-expanded', open);
  });

  // Highlight the section being read in the table of contents.
  const toc = $$('.toc a');
  if (toc.length && 'IntersectionObserver' in window) {
    const byId = new Map(toc.map((a) => [decodeURIComponent(a.hash.slice(1)), a]));
    const io = new IntersectionObserver((entries) => {
      entries.forEach((e) => {
        if (e.isIntersecting) {
          toc.forEach((a) => a.classList.remove('is-active'));
          byId.get(e.target.id)?.classList.add('is-active');
        }
      });
    }, { rootMargin: '0px 0px -70% 0px' });
    byId.forEach((_, id) => {
      const h = document.getElementById(id);
      if (h) io.observe(h);
    });
  }

  // Search: Zola's elasticlunr index, opened with "/" or the button.
  const dialog = $('[data-search]');
  const input = $('[data-search-input]');
  const results = $('[data-search-results]');
  const status = $('[data-search-status]');
  let index;
  let loading;
  const script = (src) => new Promise((ok, fail) => {
    const s = document.createElement('script');
    s.src = src;
    s.onload = ok;
    s.onerror = fail;
    document.head.append(s);
  });
  // The index and its library load once, when search is first opened.
  const load = () => {
    if (loading) return loading;
    status.textContent = "Loading documentation…";
    loading = (dialog.dataset.searchSrc || '').split(' ').filter(Boolean)
      .reduce((p, src) => p.then(() => script(src)), Promise.resolve())
      .then(() => { index = elasticlunr.Index.load(window.searchIndex); input.dispatchEvent(new Event('input')); })
      .catch(() => {
        loading = null;
        status.textContent = 'Search unavailable. Reopen to retry or browse Docs.';
      });
    return loading;
  };
  const open = () => { dialog.showModal(); input.focus(); input.select(); load(); };
  $('[data-search-open]')?.addEventListener('click', open);
  addEventListener('keydown', (e) => {
    if (e.key === '/' && !/input|textarea/i.test(document.activeElement.tagName)) {
      e.preventDefault();
      open();
    }
  });
  $('.search__close')?.addEventListener('click', () => dialog.close());
  dialog?.addEventListener('click', (e) => { if (e.target === dialog) dialog.close(); });
  input?.addEventListener('input', () => {
    const q = input.value.trim();
    if (!index) return;
    if (q.length < 2) {
      results.replaceChildren();
      status.textContent = 'Type at least two characters to search.';
      return;
    }
    const fields = { title: { boost: 3 }, description: { boost: 2 }, body: { boost: 1 } };
    const hits = index.search(q, { bool: 'AND', expand: true, fields }).slice(0, 10);
    status.textContent = hits.length ? '' : 'No matches. Try a shorter search.';
    results.replaceChildren(...hits.map(({ ref }) => {
      const doc = index.documentStore.getDoc(ref);
      const item = document.createElement('li');
      const link = document.createElement('a');
      link.href = ref;
      link.textContent = doc.title || ref;
      const detail = document.createElement('small');
      detail.textContent = doc.description || '';
      link.append(detail);
      item.append(link);
      return item;
    }));
  });
  input?.form.addEventListener('submit', (event) => {
    event.preventDefault();
    $('a', results)?.click();
  });
  dialog?.addEventListener('keydown', (event) => {
    const links = $$('a', results);
    if (!links.length || !['ArrowUp', 'ArrowDown'].includes(event.key)) return;
    event.preventDefault();
    const i = links.indexOf(document.activeElement);
    const next = event.key === 'ArrowDown' ? i + 1 : (i < 0 ? links.length - 1 : i - 1);
    (links[next] || input).focus();
  });
})();
