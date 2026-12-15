// Both player windows use the same artwork tint. Sample a small bitmap once per
// cover, and keep the default accent when the image host disallows canvas reads.
(() => {
    const pending = new WeakMap();
    window.__rmsThemeCover = (surface, url) => {
        const safe = /^https:\/\//.test(url) ? url : '';
        if (pending.get(surface) === safe) return;
        pending.set(surface, safe);
        surface.style.setProperty('--art', safe ? 'url(' + JSON.stringify(safe) + ')' : 'none');
        surface.style.removeProperty('--accent');
        if (!safe) return;
        const image = new Image();
        image.crossOrigin = 'anonymous';
        image.decoding = 'async';
        image.onload = () => {
            if (pending.get(surface) !== safe) return;
            const canvas = document.createElement('canvas');
            canvas.width = canvas.height = 12;
            const ctx = canvas.getContext('2d');
            if (!ctx) return;
            ctx.drawImage(image, 0, 0, 12, 12);
            const pixels = ctx.getImageData(0, 0, 12, 12).data;
            let x = 0, y = 0;
            for (let i = 0; i < pixels.length; i += 4) {
                const [r,g,b,a] = pixels.subarray(i, i + 4);
                x += (2 * r - g - b) * a / 255;
                y += Math.sqrt(3) * (g - b) * a / 255;
            }
            if (Math.hypot(x,y) < 1800) return;
            const hue = Math.round(Math.atan2(y,x) * 180 / Math.PI);
            surface.style.setProperty('--accent', 'hsl(' + hue + ' 88% 79%)');
        };
        image.src = safe;
    };
})();
