(() => {
    // url -> naming clues (alt text, title, caption, label, link text) for Smart Names
    const out = new Map();
    const clip = (t) => (t || '').replace(/\s+/g, ' ').trim().slice(0, 140);
    const hintsFor = (el) => {
        const h = {};
        if (!el || !el.getAttribute) return h;
        const alt = clip(el.getAttribute('alt')); if (alt) h.alt = alt;
        const title = clip(el.getAttribute('title')); if (title) h.title = title;
        const aria = clip(el.getAttribute('aria-label')); if (aria) h.aria = aria;
        const fig = el.closest && el.closest('figure');
        const cap = fig && fig.querySelector('figcaption');
        if (cap) { const c = clip(cap.innerText); if (c) h.caption = c; }
        const a = el.closest && el.closest('a');
        if (a) {
            const t = clip(a.getAttribute('title') || a.getAttribute('aria-label') || a.innerText);
            if (t && t.length <= 90) h.link = t;
        }
        // wikis (Fandom, MediaWiki) name the file on the image itself
        const iname = clip(el.getAttribute('data-image-name') || el.getAttribute('data-image-key') ||
                           (a && a.getAttribute('data-image-name')) || '');
        if (iname) h.imgname = iname;
        // gallery captions (Fandom / MediaWiki galleries, WordPress)
        const box = el.closest && el.closest('.wikia-gallery-item, .gallerybox, .wp-block-image, li.gallery-item');
        if (box) {
            const capEl = box.querySelector('.lightbox-caption, .gallerytext, .thumbcaption, figcaption, .wp-caption-text');
            const c = capEl && clip(capEl.innerText);
            if (c && !h.caption) h.caption = c;
        }
        // tables: the short text cells in the image's row, e.g. a wiki's "Name" column
        const td = el.closest && el.closest('td, th');
        const tr = td && td.closest('tr');
        if (tr) {
            const own = clip(td.innerText);
            if (own && own.length <= 60 && !h.caption) h.caption = own;
            const cells = [];
            for (const c of tr.children) {
                if (c === td || c.querySelector('img')) continue;
                const t = clip(c.innerText);
                if (t && t.length <= 60 && t.split(' ').length <= 7) cells.push(t);
            }
            if (cells.length) h.cell = cells.slice(0, 2);
        }
        return h;
    };
    const add = (u, hints) => {
        if (!u || typeof u !== 'string') return;
        u = u.trim();
        if (!u || u.startsWith('blob:') || u.startsWith('javascript:')) return;
        let key = null;
        if (u.startsWith('data:')) {
            if (u.startsWith('data:image/') && u.length > 400) key = u;   // skip tiny placeholders
        } else {
            try {
                const abs = new URL(u, location.href);
                if (abs.protocol === 'http:' || abs.protocol === 'https:' || abs.protocol === 'file:') key = abs.href;
            } catch (e) {}
        }
        if (!key) return;
        const prev = out.get(key) || {};
        for (const [k, v] of Object.entries(hints || {})) if (v && !prev[k]) prev[k] = v;
        out.set(key, prev);
    };
    const addSrcset = (ss, hints) => {
        if (ss) ss.split(/,\s+/).forEach(x => add(x.trim().split(/\s+/)[0], hints));
    };
    document.querySelectorAll('img').forEach(img => {
        const h = hintsFor(img);
        add(img.currentSrc, h); add(img.src, h);
        ['data-src', 'data-original', 'data-lazy-src', 'data-image', 'data-url', 'data-full']
            .forEach(a => add(img.getAttribute(a), h));
        addSrcset(img.getAttribute('srcset'), h); addSrcset(img.getAttribute('data-srcset'), h);
    });
    document.querySelectorAll('picture source, source[type^="image"]').forEach(s => {
        const pic = s.closest('picture');
        const h = hintsFor(pic ? pic.querySelector('img') || pic : s);
        addSrcset(s.getAttribute('srcset'), h); addSrcset(s.getAttribute('data-srcset'), h);
    });
    document.querySelectorAll('svg image').forEach(i =>
        add(i.getAttribute('href') || i.getAttribute('xlink:href'), hintsFor(i.closest('svg'))));
    document.querySelectorAll('video[poster]').forEach(v => add(v.poster, hintsFor(v)));
    const urlRe = /url\(\s*(['"]?)(.*?)\1\s*\)/g;
    const scanBg = (v, el) => {
        if (v && v !== 'none') for (const m of v.matchAll(urlRe)) add(m[2], hintsFor(el));
    };
    document.querySelectorAll('*').forEach(el => {
        scanBg(getComputedStyle(el).backgroundImage, el);
        scanBg(getComputedStyle(el, '::before').backgroundImage, el);
        scanBg(getComputedStyle(el, '::after').backgroundImage, el);
    });
    const ogAlt = document.querySelector('meta[property="og:image:alt"], meta[name="twitter:image:alt"]');
    const ogTitle = document.querySelector('meta[property="og:title"], meta[name="twitter:title"]');
    const og = {};
    if (ogAlt && ogAlt.content) og.alt = clip(ogAlt.content);
    if (ogTitle && ogTitle.content) og.title = clip(ogTitle.content);
    document.querySelectorAll('meta[property="og:image"], meta[property="og:image:url"], ' +
        'meta[name="twitter:image"], meta[name="twitter:image:src"]').forEach(m => add(m.content, og));
    document.querySelectorAll('a[href]').forEach(a => {
        const href = a.getAttribute('href') || '';
        const img = a.querySelector('img');
        if (/\.(png|jpe?g|gif|webp|avif|bmp|svg)(\?|#|$)/i.test(href) ||
            (img && /\/revision\/latest/.test(href) && /^https?:/i.test(a.href)))
            add(a.href, hintsFor(img || a));        // the full-size file a thumbnail links to
    });
    return JSON.stringify({page: document.title || '', items: [...out].map(([u, h]) => ({u, h}))});
})()
