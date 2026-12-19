// Scrolls down the page step by step so lazy-loading images load, then back to where it was.
(async () => {
    const start = window.scrollY;
    const step = Math.max(400, Math.floor(window.innerHeight * 0.8));
    const sleep = (ms) => new Promise(r => setTimeout(r, ms));
    let last = -1, same = 0;
    for (let i = 0; i < 80 && same < 3; i++) {
        window.scrollBy(0, step);
        await sleep(120);
        const h = document.documentElement.scrollHeight;
        const at = window.scrollY + window.innerHeight;
        if (at >= h - 2) { same = (h === last) ? same + 1 : 0; last = h; await sleep(250); }
    }
    window.scrollTo(0, start);
    await sleep(150);
    return true;
})()
