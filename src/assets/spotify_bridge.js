(() => {
    if (window.__rustMySpotifyInit) return;
    window.__rustMySpotifyInit = true;

    const STYLE_ID = 'rustmyspotify-native-polish';
    const CLEAN_CSS = window.__RMS_CLEAN_CSS || '';
    const SHORTCUTS_HTML = window.__RMS_SHORTCUTS_HTML || '';

    const injectStyle = () => {
        const parent = document.head || document.documentElement;
        if (!parent || document.getElementById(STYLE_ID)) return;
        const style = document.createElement('style');
        style.id = STYLE_ID;
        style.textContent = CLEAN_CSS;
        parent.appendChild(style);
    };

    try {
        Object.defineProperty(window, 'onbeforeunload', { configurable: true, get: () => null, set: () => {} });
    } catch (_) {}

    const detectOs = () => {
        const h = `${navigator.platform || ''} ${navigator.userAgent || ''}`.toLowerCase();
        return h.includes('mac') ? 'macos' : (h.includes('win') ? 'windows' : 'linux');
    };

    const state = {
        shield: true, blocked: 0, volume: 100, muted: false, maximized: false,
        playing: null, updateVersion: '', nativeMixer: true,
        spotdlEnabled: true, spotdlAvailable: true, accountTier: 'unknown',
        platformOs: detectOs(), appVersion: ''
    };
    window.__rmsState = state;

    const RUST_EMBLEM =
        '<defs>' +
            '<radialGradient id="rms-nav-rust" cx="34%" cy="28%" r="76%">' +
                '<stop offset="0%" stop-color="#2c2624"/><stop offset="56%" stop-color="#1b1817"/>' +
                '<stop offset="86%" stop-color="#6e3e22"/><stop offset="100%" stop-color="#3a2013"/>' +
            '</radialGradient>' +
            '<linearGradient id="rms-nav-rim" x1="15%" y1="12%" x2="85%" y2="88%">' +
                '<stop offset="0%" stop-color="#d18752" stop-opacity="0.88"/>' +
                '<stop offset="55%" stop-color="#a96136" stop-opacity="0.44"/>' +
                '<stop offset="100%" stop-color="#6e3e22" stop-opacity="0.90"/>' +
            '</linearGradient>' +
        '</defs>' +
        '<circle cx="12" cy="12" r="10.8" fill="url(#rms-nav-rust)" stroke="url(#rms-nav-rim)" stroke-width="0.95"/>' +
        '<path d="M2.6 9.3c1.8-2.7 4.4-4 6.9-3-2 1.3-3.5 3.6-4.5 6.5-.9-.8-1.9-2-2.4-3.5z" fill="#a96136" opacity="0.48"/>' +
        '<path d="M16.1 18.6c2.1-1.3 3.7-3.5 4.2-5.8-1.7 1.8-3.6 2.7-6.3 3.3.7 1 1.3 1.8 2.1 2.5z" fill="#d18752" opacity="0.42"/>' +
        '<path d="M6.8 9.2c3.5-1.1 7.6-.8 10.6.9M7.6 12.6c2.9-.8 6.2-.6 8.7.8M8.4 15.8c2.3-.6 4.9-.4 6.9.6" stroke="#ece0d6" stroke-width="1.85" stroke-linecap="round" fill="none"/>';

    const replaceClassicSpotifyLogo = () => {
        if (!document.documentElement) return;
        const nodes = document.querySelectorAll(
            '#global-nav-bar svg[aria-label="Spotify" i], #global-nav-bar a[href="/"]:not([data-testid="home-button"]) svg, #global-nav-bar [data-testid="spotify-logo"], header svg[aria-label="Spotify" i]'
        );
        for (const node of nodes) {
            if (!node || node.dataset.rmsLogoSwapped === '1') continue;
            if (node.closest('[data-testid="home-button"], [data-testid="search-icon"], [data-testid="browse-button"], #rms-titlebar-host, #rms-kbd-host')) continue;
            const oldSvg = node.tagName.toLowerCase() === 'svg' ? node : node.querySelector('svg');
            if (!oldSvg || oldSvg.dataset.rmsLogoSwapped === '1') continue;
            const rect = oldSvg.getBoundingClientRect();
            const sz = rect.width >= 24 && rect.width <= 44 ? Math.round(rect.width) : 32;
            const custom = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
            custom.setAttribute('viewBox', '0 0 24 24');
            custom.setAttribute('width', String(sz));
            custom.setAttribute('height', String(sz));
            custom.setAttribute('aria-label', 'RustMySpotify');
            custom.dataset.rmsLogoSwapped = '1';
            custom.style.cssText = 'display:block;flex-shrink:0;';
            custom.innerHTML = RUST_EMBLEM;
            oldSvg.replaceWith(custom);
            const parentLink = custom.closest('a, [data-testid="spotify-logo"]');
            if (parentLink) {
                parentLink.dataset.rmsLogoSwapped = '1';
                parentLink.setAttribute('aria-label', 'RustMySpotify');
                parentLink.setAttribute('title', 'RustMySpotify');
            }
        }
    };

    const findDownloadableUrl = () => {
        const mediaRe = /^https:\/\/open\.spotify\.com\/(track|playlist|album|artist|episode|show)\/[A-Za-z0-9_-]+/;
        const pageMatch = location.href.match(mediaRe);
        if (pageMatch) return pageMatch[0];
        const link = document.querySelector('a[data-testid="context-item-link"]');
        const m = link?.href?.match(mediaRe);
        return m ? m[0] : null;
    };

    const syncTracklistFocus = () => {
        document.querySelectorAll('[data-testid="tracklist-row"]:not([data-rms-kbd-row])').forEach((row) => {
            row.setAttribute('data-rms-kbd-row', '1');
            if (!row.hasAttribute('tabindex')) row.setAttribute('tabindex', '0');
            row.addEventListener('keydown', (e) => {
                if (e.target === row && e.key === 'Enter') {
                    e.preventDefault();
                    e.stopPropagation();
                    const btn = row.querySelector('[data-testid="play-button"], button[aria-label*="Play" i], button');
                    if (btn) btn.click();
                    else row.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
                }
            });
        });
    };

    let lastCanDl = null;
    // Promo surfaces ("Install App", "Download the free app", "Explore Premium")
    // re-render with fresh nodes, so hide them by text on every sync.
    const PROMO_RE = /^(install app|download the free app|get the free app|explore premium|upgrade to premium|get premium)$/i;
    const hidePromos = () => {
        const host = document.getElementById('global-nav-bar');
        if (!host) return;
        for (const el of host.querySelectorAll('button, a')) {
            if (el.closest('#rms-titlebar-host, #rms-kbd-host')) continue;
            const text = (el.textContent || '').replace(/\s+/g, ' ').trim();
            if (PROMO_RE.test(text) && el.style.display !== 'none') {
                el.style.display = 'none';
                el.dataset.rmsPromo = '1';
            }
        }
    };

    // Collapse the right-sidebar grid slot cleanly when it is empty or only
    // holds Spotify's "Download Spotify for ..." desktop upsell card. Real
    // panels (Queue, Now Playing, Connect, Friends) stay 100% native so their
    // own Show/Hide/Close buttons work without leaving an empty skeleton box.
    const syncRightPanel = () => {
        const main = document.getElementById('main-view');
        const panel = document.getElementById('Desktop_PanelContainer_Id');
        const rootGrid = main?.parentElement;
        if (!main || !rootGrid) return;
        let rightSlot = null;
        if (panel) {
            let cur = panel;
            while (cur && cur.parentElement !== rootGrid) cur = cur.parentElement;
            if (cur && cur !== main) rightSlot = cur;
        }
        if (!rightSlot) {
            rightSlot = Array.from(rootGrid.children).find((el) => {
                if (el === main || el.id === 'Desktop_LeftSidebar_Id' || el.id === 'global-nav-bar' || el.id === 'lyrics-cinema') return false;
                return getComputedStyle(el).gridArea === 'right-sidebar';
            }) || null;
        }
        if (!rightSlot) return;

        const target = panel || rightSlot;
        const text = (target.textContent || '').trim();
        const hasRealPanel = Boolean(
            target.querySelector(
                '[data-testid="queue-page"], [data-testid="NPV"], [data-testid="now-playing-view"], [data-testid="connect-picker"], [data-testid="tracklist-row"], [aria-label*="Queue" i], [aria-label*="Now playing" i], [aria-label*="Connect to a device" i], [aria-label*="Friend Activity" i]'
            )
        );
        const isDownloadPromo = !hasRealPanel && (
            Boolean(target.querySelector('a[href*="/download"], button[aria-label*="Download" i]')) ||
            /Download Spotify for|Get the Spotify app|Enjoy high-quality audio, offline playback/i.test(text)
        );
        const shouldCollapse = !hasRealPanel && (text.length === 0 || isDownloadPromo);

        if (shouldCollapse) {
            if (rightSlot.dataset.rmsEmptyRight !== '1') {
                rightSlot.dataset.rmsEmptyRight = '1';
            }
            if (rootGrid.style.getPropertyValue('--right-sidebar-width') !== '0px') {
                rootGrid.style.setProperty('--right-sidebar-width', '0px');
            }
        } else {
            if (rightSlot.dataset.rmsEmptyRight) {
                delete rightSlot.dataset.rmsEmptyRight;
            }
            if (rootGrid.style.getPropertyValue('--right-sidebar-width') === '0px') {
                rootGrid.style.removeProperty('--right-sidebar-width');
            }
        }
    };

    const syncDom = () => {
        if (!document.documentElement) return;
        document.documentElement.dataset.rmsOs = state.platformOs;
        document.documentElement.dataset.rmsSeparateBar = window.__rmsSeparateBar ? '1' : '0';
        document.documentElement.dataset.rmsTier = state.accountTier || 'unknown';
        replaceClassicSpotifyLogo();
        hidePromos();
        syncRightPanel();
        syncTracklistFocus();
        if (window.__rmsSeparateBar) {
            const canDl = Boolean(findDownloadableUrl());
            if (canDl !== lastCanDl) {
                lastCanDl = canDl;
                window.ipc?.postMessage(canDl ? 'dl:ready:1' : 'dl:ready:0');
            }
        }
    };

    // Image downscaling with error fallback
    const shrinkImg = (raw) => {
        if (typeof raw !== 'string' || (!raw.includes('scdn.co') && !raw.includes('spotifycdn.com'))) return raw;
        return raw
            .replace('ab67616d0000b273', 'ab67616d00001e02')
            .replace('ab6761610000e5eb', 'ab67616100005174')
            .replace('ab67706f00000003', 'ab67706f00000002')
            .replace('mosaic.scdn.co/640/', 'mosaic.scdn.co/300/');
    };
    const optimizeImg = (img) => {
        if (!img || img.tagName !== 'IMG') return;
        if (!img.dataset.rmsOpt) {
            img.dataset.rmsOpt = '1';
            img.decoding = 'async';
            if (!img.loading) img.loading = 'lazy';
            img.addEventListener('error', () => {
                const orig = img.dataset.rmsOrigSrc;
                if (orig && img.src !== orig) { img.dataset.rmsFallback = orig; img.dataset.rmsOrigSrc = ''; img.setAttribute('src', orig); }
            });
        }
        const cur = img.getAttribute('src');
        if (cur && cur !== img.dataset.rmsFallback) {
            const next = shrinkImg(cur);
            if (next !== cur) {
                if (!img.dataset.rmsOrigSrc) img.dataset.rmsOrigSrc = cur;
                img.setAttribute('src', next);
            }
        }
        const srcset = img.getAttribute('srcset');
        if (srcset && srcset.includes('640w')) {
            const trimmed = srcset.split(',').filter((p) => !/\s640w\b/.test(p)).join(',');
            if (trimmed && trimmed !== srcset) img.setAttribute('srcset', trimmed);
        }
    };
    try {
        const desc = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, 'src');
        if (desc?.set && desc?.get) {
            Object.defineProperty(HTMLImageElement.prototype, 'src', {
                configurable: true, enumerable: true,
                get() { return desc.get.call(this); },
                set(val) {
                    const next = this.dataset.rmsFallback === val ? val : shrinkImg(val);
                    if (next !== val && !this.dataset.rmsOrigSrc) this.dataset.rmsOrigSrc = val;
                    return desc.set.call(this, next);
                }
            });
        }
    } catch (_) {}

    // Media / ad-skip tracking + account tier check
    const trackedMedia = new Set();
    let adSkipReported = false;
    let adBtnSkipped = false;
    let inAdBreak = false;
    let adRushTimer = null;

    const isAdPlayingNow = () => {
        if (!state.shield) return false;
        const docTitle = (document.title || '').trim();
        if (/^Advertisement\b/i.test(docTitle)) return true;
        const metaTitle = (navigator.mediaSession?.metadata?.title || '').trim();
        if (/^Advertisement\b/i.test(metaTitle)) return true;
        return Boolean(document.querySelector(
            '[data-testid="context-item-info-ad-title"], [data-testid="context-item-info-ad-subtitle"], [data-testid="context-item-info-ad"], [data-testid="ad-countdown-timer"], [data-testid="ad-title"], [data-testid="ad-link"], [data-testid="now-playing-widget"] a[href*="ads.spotify.com"], [data-testid="now-playing-bar"] [aria-label*="Advertisement" i]'
        ));
    };

    const rushAdMedia = (el) => {
        if (!el) return;
        if (el.__rmsSavedMute === undefined) el.__rmsSavedMute = el.muted;
        if (el.__rmsSavedRate === undefined) el.__rmsSavedRate = el.playbackRate || 1;
        el.muted = true;
        try {
            if (el.playbackRate < 16) el.playbackRate = 16;
            el.defaultPlaybackRate = 16;
        } catch (_) {}
        if (!el.paused && !el.ended && Number.isFinite(el.duration) && el.duration > 0.35 && el.readyState >= 1) {
            let maxBuf = 0;
            try {
                for (let i = 0; i < el.buffered.length; i++) {
                    const end = el.buffered.end(i);
                    if (end > maxBuf) maxBuf = end;
                }
            } catch (_) {}
            if (maxBuf > el.currentTime + 0.35) {
                try {
                    el.currentTime = Math.min(el.duration - 0.12, maxBuf - 0.08);
                } catch (_) {}
            } else if (el.src && !el.src.startsWith('blob:') && el.currentTime < el.duration - 0.25) {
                try {
                    el.currentTime = el.duration - 0.12;
                } catch (_) {}
            }
        }
    };

    const registerMedia = (el) => {
        if (!el || (el.tagName !== 'AUDIO' && el.tagName !== 'VIDEO')) return;
        trackedMedia.add(el);
        if (!el.__rmsTracked) {
            el.__rmsTracked = true;
            const onEvent = () => handleAdPlayback();
            for (const ev of ['play', 'playing', 'loadedmetadata', 'durationchange', 'ratechange']) {
                el.addEventListener(ev, onEvent, true);
            }
            el.addEventListener('timeupdate', () => {
                if (inAdBreak || isAdPlayingNow()) handleAdPlayback();
            }, true);
        }
        if (!state.nativeMixer) {
            el.volume = Math.max(0, Math.min(1, state.volume / 100));
            if (!inAdBreak) el.muted = state.muted;
        }
        if (inAdBreak) rushAdMedia(el);
    };
    try {
        const origCreate = document.createElement.bind(document);
        document.createElement = function(tagName, opts) {
            const el = origCreate(tagName, opts);
            if (typeof tagName === 'string' && /^(audio|video)$/i.test(tagName)) registerMedia(el);
            return el;
        };
    } catch (_) {}
    try {
        const OrigAudio = window.Audio;
        if (typeof OrigAudio === 'function') {
            window.Audio = function(...args) {
                const el = new OrigAudio(...args);
                registerMedia(el);
                return el;
            };
            window.Audio.prototype = OrigAudio.prototype;
        }
    } catch (_) {}
    try {
        const origPlay = HTMLMediaElement.prototype.play;
        HTMLMediaElement.prototype.play = function(...args) {
            registerMedia(this);
            return origPlay.apply(this, args);
        };
    } catch (_) {}
    try {
        const origFetch = window.fetch.bind(window);
        const adRe = /https?:\/\/[^/]*spclient[^/]*\.spotify\.com\/(?:ads|ad-logic|ads-identity-web-enricher|ad-dsa-metadata-lookup|sponsoredplaylist|gabo-receiver-service|sponsored-content)\b|https?:\/\/(?:adeventtracker|ads-fa|ads)\.spotify\.com\b/i;
        window.fetch = async function(input, init) {
            const url = typeof input === 'string' ? input : (input && input.url) || '';
            if (state.shield && adRe.test(url)) {
                window.ipc?.postMessage('ad:skipped');
                return new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } });
            }
            return origFetch(input, init);
        };
    } catch (_) {}

    let reportedTier = '';
    let settledTimer = null;
    const reportTier = (tier) => {
        if ((tier !== 'premium' && tier !== 'free') || tier === reportedTier) return;
        reportedTier = tier;
        state.accountTier = tier;
        window.ipc?.postMessage(`account:${tier}`);
    };
    const inspectAccountDom = () => {
        const upgrade = document.querySelector('[data-testid="upgrade-button"], [data-testid="explore-premium-button"], a[href*="/premium"]');
        if (upgrade) {
            const t = (upgrade.textContent || '').trim().toLowerCase();
            if (!t || t.includes('premium') || t.includes('upgrade')) {
                if (settledTimer) { clearTimeout(settledTimer); settledTimer = null; }
                reportTier('free'); syncDom(); return;
            }
        }
        for (const el of document.querySelectorAll('#global-nav-bar button, #global-nav-bar a, header button, header a')) {
            if (el.closest('#rms-titlebar-host, #rms-kbd-host')) continue;
            if (/^(Explore Premium|Upgrade|Upgrade to Premium)$/i.test((el.textContent || '').trim())) {
                el.dataset.rmsHideUpgrade = '1';
                if (settledTimer) { clearTimeout(settledTimer); settledTimer = null; }
                reportTier('free'); syncDom(); return;
            }
        }
        if (document.querySelector('[data-testid="user-widget-link"]') && !reportedTier && !settledTimer) {
            settledTimer = setTimeout(() => {
                settledTimer = null;
                if (!reportedTier) {
                    const hasUp = Boolean(document.querySelector('[data-testid="upgrade-button"], [data-testid="explore-premium-button"], [data-rms-hide-upgrade="1"]'));
                    reportTier(hasUp ? 'free' : 'premium');
                    syncDom();
                }
            }, 2200);
        }
    };

    const handleAdPlayback = () => {
        document.querySelectorAll('audio, video').forEach(registerMedia);
        const adNow = isAdPlayingNow();
        if (adNow) {
            inAdBreak = true;
            if (!adSkipReported) { adSkipReported = true; window.ipc?.postMessage('ad:skipped'); }
            if (!adBtnSkipped) {
                const skipBtn = document.querySelector('[data-testid="control-button-skip-forward"]');
                if (skipBtn && !skipBtn.disabled && skipBtn.getAttribute('aria-disabled') !== 'true') {
                    adBtnSkipped = true;
                    skipBtn.click();
                }
            }
            trackedMedia.forEach(rushAdMedia);
            if (!adRushTimer) {
                adRushTimer = setInterval(() => {
                    if (!isAdPlayingNow()) { handleAdPlayback(); return; }
                    trackedMedia.forEach(rushAdMedia);
                }, 60);
            }
        } else if (inAdBreak) {
            inAdBreak = false; adSkipReported = false; adBtnSkipped = false;
            if (adRushTimer) { clearInterval(adRushTimer); adRushTimer = null; }
            trackedMedia.forEach((el) => {
                try {
                    el.playbackRate = el.__rmsSavedRate ?? 1;
                    el.defaultPlaybackRate = 1;
                } catch (_) {}
                delete el.__rmsSavedRate;
                el.muted = state.nativeMixer ? (el.__rmsSavedMute ?? false) : state.muted;
                delete el.__rmsSavedMute;
            });
        }
        window.__rmsInAdBreak = () => inAdBreak;
        if (!state.nativeMixer && !inAdBreak) {
            const v = Math.max(0, Math.min(1, state.volume / 100));
            trackedMedia.forEach((el) => { if (Math.abs(el.volume - v) > 0.01) el.volume = v; if (el.muted !== state.muted) el.muted = state.muted; });
        }
    };

    const detectIsPlaying = () => {
        if (navigator.mediaSession?.playbackState === 'playing') return true;
        if (navigator.mediaSession?.playbackState === 'paused') return false;
        const btn = document.querySelector('[data-testid="control-button-playpause"]');
        if (btn) return /pause|pausar|pausieren|pausa|mettre en pause/i.test(btn.getAttribute('aria-label') || '');
        return null;
    };

    // One observation drives native progress, track snapshots and the lyric clock.
    const sliderSelector = '[data-testid="playback-progressbar"] input[type="range"], [data-testid="progress-bar"] input[type="range"]';
    const progressRange = () => document.querySelector(sliderSelector);
    const getProgress = () => {
        const input = progressRange();
        const min = Number(input?.min) || 0;
        const span = Number(input?.max) - min;
        if (inAdBreak || !(span > 0)) return [0, 0];
        // Disambiguate long recordings with a seconds range and short previews in ms.
        const time = document.querySelector('[data-testid="playback-duration"]')?.textContent || '';
        const seconds = /^\s*\d+(?::\d\d){1,2}\s*$/.test(time)
            ? time.split(':').reduce((s, v) => s * 60 + Number(v), 0) : 0;
        const scale = (seconds ? Math.abs(seconds - span) <= 1 : span < 3600) ? 1000 : 1;
        return [Math.round(Math.min(span, Math.max(0, Number(input.value) - min)) * scale), Math.round(span * scale)];
    };
    let lastProgressSent = '';
    let transient = '', errorReset, reconcile;
    let showProgress = true;
    try { showProgress = localStorage.getItem('rms.taskbar') !== 'off'; } catch {}
    window.__rmsProgressEnabled = () => showProgress;
    window.__rmsToggleProgress = () => {
        showProgress = !showProgress;
        try { localStorage.setItem('rms.taskbar', showProgress ? 'on' : 'off'); } catch {}
        syncPlaybackState();
    };
    const syncPlaybackState = (seek = false) => {
        const playing = detectIsPlaying();
        if (playing !== null && playing !== state.playing) {
            state.playing = playing;
            window.ipc?.postMessage(playing ? 'state:playing' : 'state:paused');
        }
        const [posMs, durMs] = getProgress();
        const status = window.__rmsOnTrackTick?.(posMs, durMs, seek) || {};
        if (status.changed || seek || (!state.playing && transient === 'loading')) transient = '';
        let progress = durMs ? Math.round(posMs * 1000 / durMs) : 'none';
        if (transient === 'loading' && !posMs && state.playing) progress = 'loading';
        if (transient === 'error') progress = 'error';
        if (!showProgress || inAdBreak) progress = 'none';
        if (progress !== lastProgressSent) {
            lastProgressSent = progress;
            window.ipc?.postMessage('progress:' + progress);
        }
    };
    window.__rmsSamplePlayback = () => syncPlaybackState();
    const onSeek = () => {
        syncPlaybackState(true);
        clearTimeout(reconcile);
        reconcile = setTimeout(() => syncPlaybackState(), 180);
    };
    for (const type of ['input', 'change']) {
        document.addEventListener(type, e => {
            if (e.target.matches?.(sliderSelector)) onSeek();
        }, true);
    }
    // Only accept media states from the current song, never from unrelated previews.
    for (const type of ['waiting', 'playing', 'pause', 'seeked', 'ended', 'error']) {
        document.addEventListener(type, e => {
            const audio = e.target;
            if (!(audio instanceof HTMLAudioElement) || inAdBreak) return;
            const [,duration] = getProgress();
            if (!duration || !Number.isFinite(audio.duration) || Math.abs(audio.duration * 1000 - duration) > 1500) return;
            clearTimeout(errorReset);
            transient = type === 'waiting' ? 'loading' : type === 'error' ? 'error' : '';
            if (transient === 'error') errorReset = setTimeout(() => { transient = ''; syncPlaybackState(); }, 4000);
            if (type === 'seeked') onSeek();
            else syncPlaybackState();
        }, true);
    }
    document.addEventListener('visibilitychange', () => { if (!document.hidden) syncPlaybackState(); });

    // Compact titlebar host (macOS inline bar + cross-platform volume/settings popover)
    const mountTitlebar = () => {
        if (document.getElementById('rms-titlebar-host')) return;
        const root = document.documentElement || document.body;
        if (!root) return;
        const host = document.createElement('div');
        host.id = 'rms-titlebar-host';
        host.style.cssText = 'position:fixed;top:0;left:0;right:0;height:38px;z-index:2147483647;pointer-events:auto;';
        const shadow = host.attachShadow({ mode: 'open' });
        shadow.innerHTML = `
            <style>
                :host { --rms-bg:#0c0c0e; --rms-text:oklch(0.95 0 0); --rms-muted:oklch(0.68 0 0); --rms-green:#1ed760; --rms-rust:#de722b; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif; }
                * { box-sizing:border-box; }
                :host([data-separate-bar="1"]) .titlebar { display:none !important; }
                :host([data-separate-bar="1"]) .popover { top:8px; right:12px; }
                .titlebar { height:52px; display:flex; align-items:center; justify-content:space-between; gap:8px; background:var(--rms-bg); border-bottom:1px solid rgb(255 255 255 / 0.08); padding:0 14px 0 96px; user-select:none; }
                .titlebar:not([data-os="macos"]) { display:none; }
                .drag-zone { flex:1; min-width:0; height:100%; display:flex; align-items:center; gap:9px; overflow:hidden; }
                .app-title { font-size:12.5px; font-weight:600; color:var(--rms-muted); white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
                .tools { display:inline-flex; align-items:center; gap:6px; }
                .pill { appearance:none; border:0; background:rgb(255 255 255 / 0.06); box-shadow:0 0 0 1px rgb(255 255 255 / 0.11); color:var(--rms-text); display:inline-flex; align-items:center; justify-content:center; width:28px; height:24px; border-radius:999px; cursor:pointer; }
                .pill:hover { background:rgb(255 255 255 / 0.14); box-shadow:none; }
                .pill.active-shield { color:var(--rms-text); box-shadow:none; }
                .pill.off { color:var(--rms-muted); opacity:0.65; }
                .pill.ready-dl { color:var(--rms-text); box-shadow:none; }
                .pill.disabled-dl { display:none; }
                .pill.update-pill { display:none; width:auto; padding:0 10px; gap:5px; background:rgb(30 215 96 / 0.16); color:var(--rms-green); font-size:11px; font-weight:600; }
                .pill.update-pill.visible { display:inline-flex; }
                .pill svg { width:13px; height:13px; stroke:currentColor; fill:none; stroke-width:1.9; stroke-linecap:round; stroke-linejoin:round; }
                .popover { position:fixed; top:54px; right:16px; width:252px; padding:12px; border-radius:14px; background:#1c1d22; box-shadow:0 0 0 1px rgb(255 255 255 / 0.12), 0 16px 36px rgb(0 0 0 / 0.65); color:var(--rms-text); display:none; flex-direction:column; gap:9px; pointer-events:auto; z-index:2147483647; }
                .popover.open { display:flex; }
                .row { display:flex; justify-content:space-between; align-items:center; font-size:12px; }
                .pct { color:var(--rms-green); font-weight:700; font-variant-numeric:tabular-nums; }
                input[type="range"] { width:100%; accent-color:var(--rms-green); cursor:pointer; }
                .mute-btn, .pop-btn { appearance:none; border:0; border-radius:8px; padding:7px 10px; background:rgb(255 255 255 / 0.08); color:var(--rms-text); font-size:11.5px; font-weight:600; cursor:pointer; display:flex; align-items:center; justify-content:space-between; }
                .mute-btn:hover, .pop-btn:hover { background:rgb(255 255 255 / 0.14); }
                .mute-btn.muted { background:rgb(30 215 96 / 0.18); color:var(--rms-green); }
                .pop-sep { height:1px; background:rgb(255 255 255 / 0.08); }
                .spotdl-setup { display:none; flex-direction:column; gap:6px; padding:8px; border-radius:9px; background:rgb(222 114 43 / 0.10); border:1px solid rgb(222 114 43 / 0.25); font-size:11px; color:oklch(0.85 0 0); }
                .spotdl-setup.open { display:flex; }
                .sub { font-size:10.5px; color:var(--rms-muted); text-align:center; }
                .rms-toast { position:fixed; bottom:94px; left:50%; transform:translateX(-50%) translateY(8px); padding:8px 14px; border-radius:999px; background:oklch(0.22 0.012 250 / 0.96); border:1px solid rgb(255 255 255 / 0.14); color:var(--rms-text); font-size:12px; font-weight:600; box-shadow:0 10px 28px rgb(0 0 0 / 0.55); opacity:0; pointer-events:none; transition:opacity 160ms ease, transform 160ms ease; z-index:2147483647; }
                .rms-toast.show { opacity:1; transform:translateX(-50%) translateY(0); }
                :focus-visible { outline:2px solid var(--rms-green); outline-offset:2px; }
            </style>
            <div class="titlebar" id="titlebar">
                <div class="drag-zone" id="drag-zone">
                    <svg width="18" height="18" viewBox="0 0 24 24">${RUST_EMBLEM}</svg>
                    <span class="app-title" id="app-title">RustMySpotify</span>
                </div>
                <div class="tools">
                    <button class="pill update-pill" id="upd-btn"><span id="upd-label">Update</span></button>
                    <button class="pill" id="dl-btn" title="Download via spotdl"><svg viewBox="0 0 24 24"><path d="M12 3v12"/><polyline points="7 10 12 15 17 10"/><path d="M5 20h14"/></svg></button>
                    <button class="pill active-shield" id="shield-btn" title="Brave Ad Shield"><svg viewBox="0 0 24 24"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg></button>
                    <button class="pill" id="vol-btn" title="Volume &amp; Settings"><svg id="vol-icon" viewBox="0 0 24 24"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/></svg></button>
                </div>
            </div>
            <div class="popover" id="vol-pop" role="dialog" aria-label="RustMySpotify Menu">
                <div class="row"><span>App Volume</span><span class="pct" id="pop-pct">100%</span></div>
                <input id="vol-range" type="range" min="0" max="100" value="100" />
                <button class="mute-btn" id="mute-btn">Mute App</button>
                <div class="pop-sep"></div>
                <div class="row"><span style="color:var(--rms-muted)">Spotify Tier</span><span id="tier-label" style="font-weight:700">Detecting</span></div>
                <button class="pop-btn" id="cmd-open-btn"><span>Command Palette</span><span>Ctrl+K</span></button>
                <button class="pop-btn" id="lyrics-open-btn"><span>Word-by-Word Lyrics</span><span>Y</span></button>
                <button class="pop-btn" id="mini-open-btn"><span>Mini Player</span><span>Ctrl+M</span></button>
                <button class="pop-btn" id="stats-open-btn"><span>Listening Stats &amp; Wrapped</span><span>↗</span></button>
                <button class="pop-btn" id="priv-toggle-btn"><span>Private Session (6h)</span><span id="priv-state-lbl">Off</span></button>
                <div class="pop-sep"></div>
                <button class="pop-btn" id="kbd-help-btn"><span>Keyboard &amp; Hotkeys</span><span>?</span></button>
                <button class="pop-btn" id="spotdl-toggle-btn"><span>spotdl Downloads</span><span id="spotdl-state-label">Enabled</span></button>
                <div class="spotdl-setup" id="spotdl-setup-card">
                    <div><strong>spotdl missing in PATH.</strong> Install via <code>pip install spotdl</code> or disable button.</div>
                    <button class="pop-btn" id="spotdl-proceed-btn">Try Download Anyway</button>
                    <button class="pop-btn" id="spotdl-decline-btn">Disable Downloads</button>
                </div>
                <button class="pop-btn" id="bug-btn"><span>Report Bug (Screenshot)</span><span>↗</span></button>
                <button class="pop-btn" id="feedback-btn"><span>Request Feature</span><span>↗</span></button>
                <div class="sub" id="pop-ver-lbl">RustMySpotify</div>
            </div>
            <div class="rms-toast" id="rms-toast" role="status" aria-live="polite"></div>`;

        const $ = (id) => shadow.getElementById(id);
        const pop = $('vol-pop'), volBtn = $('vol-btn'), range = $('vol-range'), popPct = $('pop-pct');
        const muteBtn = $('mute-btn'), shieldBtn = $('shield-btn'), dlBtn = $('dl-btn'), updBtn = $('upd-btn');
        const setupCard = $('spotdl-setup-card');

        const render = () => {
            if (window.__rmsSeparateBar) {
                host.setAttribute('data-separate-bar', '1');
                host.style.pointerEvents = 'none';
                host.style.height = '0px';
            } else {
                host.removeAttribute('data-separate-bar');
                host.style.pointerEvents = 'auto';
                host.style.height = state.platformOs === 'macos' ? '52px' : '0px';
            }
            $('titlebar').dataset.os = state.platformOs;
            $('app-title').textContent = (document.title || '').replace(/\s*[–-]\s*Web Player/i, '').trim() || 'RustMySpotify';
            $('pop-ver-lbl').textContent = state.appVersion ? `RustMySpotify • v${state.appVersion}` : 'RustMySpotify';
            const hasDl = state.spotdlEnabled && Boolean(findDownloadableUrl());
            dlBtn.classList.toggle('ready-dl', hasDl);
            dlBtn.classList.toggle('disabled-dl', !state.spotdlEnabled);
            $('spotdl-state-label').textContent = state.spotdlEnabled ? 'Enabled' : 'Disabled';
            if (!state.spotdlEnabled) setupCard.classList.remove('open');
            $('tier-label').textContent = state.accountTier === 'premium' ? 'Premium' : (state.accountTier === 'free' ? 'Free' : 'Detecting');
            updBtn.classList.toggle('visible', Boolean(state.updateVersion));
            if (state.updateVersion) $('upd-label').textContent = `Update v${state.updateVersion}`;
            shieldBtn.classList.toggle('active-shield', state.shield);
            shieldBtn.classList.toggle('off', !state.shield);
            range.value = String(state.volume);
            popPct.textContent = state.muted ? 'Muted' : `${state.volume}%`;
            muteBtn.classList.toggle('muted', state.muted);
            muteBtn.textContent = state.muted ? 'Unmute App' : 'Mute App';
            volBtn.classList.toggle('off', state.muted || state.volume === 0);
        };

        const focusPop = () => { if (pop.classList.contains('open')) setTimeout(() => range.focus(), 20); };
        const closePop = (returnBar) => {
            if (!pop.classList.contains('open')) return false;
            pop.classList.remove('open');
            if (returnBar) {
                if (window.__rmsSeparateBar) window.ipc?.postMessage('nav:focus_bar');
                else volBtn.focus();
            }
            return true;
        };

        $('drag-zone').addEventListener('mousedown', (e) => { if (e.button === 0 && e.detail === 1) window.ipc?.postMessage('win:drag'); });
        $('drag-zone').addEventListener('dblclick', (e) => { if (e.button === 0) window.ipc?.postMessage('win:maximize'); });
        $('upd-btn').addEventListener('click', () => window.ipc?.postMessage('update:apply'));
        shieldBtn.addEventListener('click', () => window.ipc?.postMessage('shield:toggle'));
        $('cmd-open-btn').addEventListener('click', () => { closePop(false); window.__rmsOpenCommandPalette?.(); });
        $('lyrics-open-btn').addEventListener('click', () => { closePop(false); window.__rmsToggleLyricsDrawer?.(); });
        $('mini-open-btn').addEventListener('click', () => { closePop(false); window.ipc?.postMessage('mini:toggle'); });
        $('stats-open-btn').addEventListener('click', () => { closePop(false); window.__rmsOpenStats?.(); });
        $('priv-toggle-btn').addEventListener('click', () => { window.ipc?.postMessage('private:toggle'); });
        $('kbd-help-btn').addEventListener('click', () => { closePop(false); window.__rmsToggleShortcutsHelp?.(); });
        $('spotdl-toggle-btn').addEventListener('click', () => window.ipc?.postMessage('spotdl:toggle'));
        $('spotdl-proceed-btn').addEventListener('click', () => {
            setupCard.classList.remove('open'); closePop(false);
            const u = findDownloadableUrl(); if (u) window.ipc?.postMessage(`spotdl:${u}`);
        });
        $('spotdl-decline-btn').addEventListener('click', () => { setupCard.classList.remove('open'); closePop(false); window.ipc?.postMessage('spotdl:disable'); });
        $('bug-btn').addEventListener('click', () => { closePop(false); window.ipc?.postMessage('feedback:bug'); });
        $('feedback-btn').addEventListener('click', () => { closePop(false); window.ipc?.postMessage('feedback:feature'); });
        muteBtn.addEventListener('click', () => window.ipc?.postMessage('mute:toggle'));
        let volRaf = false;
        range.addEventListener('input', () => {
            state.volume = Number(range.value);
            if (state.volume > 0 && state.muted) state.muted = false;
            render();
            if (!volRaf) { volRaf = true; requestAnimationFrame(() => { volRaf = false; window.ipc?.postMessage(`volume:${state.volume}`); }); }
        });
        dlBtn.addEventListener('click', () => window.__rmsTriggerBarDownload?.());
        volBtn.addEventListener('click', (e) => { e.stopPropagation(); pop.classList.toggle('open'); focusPop(); });
        pop.addEventListener('click', (e) => e.stopPropagation());
        pop.addEventListener('keydown', (e) => {
            if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); closePop(true); return; }
            if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                const items = Array.from(pop.querySelectorAll('input, button')).filter((el) => getComputedStyle(el).display !== 'none' && el.offsetParent !== null);
                const idx = items.indexOf(shadow.activeElement);
                if (idx >= 0) {
                    e.preventDefault(); e.stopPropagation();
                    items[(idx + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length]?.focus();
                }
            }
        });
        document.addEventListener('click', () => pop.classList.remove('open'));

        window.__rmsToggleBarPopover = () => { pop.classList.toggle('open'); focusPop(); };
        window.__rmsCloseBarPopover = () => closePop(false);
        window.__rmsTriggerDownload = () => {
            if (!state.spotdlEnabled) { pop.classList.add('open'); window.ipc?.postMessage('toast:Downloads disabled'); return; }
            const u = findDownloadableUrl();
            if (!u) { window.ipc?.postMessage('toast:Open a song, playlist, or album first'); return; }
            if (!state.spotdlAvailable) { pop.classList.add('open'); setupCard.classList.add('open'); focusPop(); return; }
            window.ipc?.postMessage(`spotdl:${u}`);
        };
        window.__rmsTriggerBarDownload = window.__rmsTriggerDownload;
        let toastTimer = null;
        window.__rmsShowToast = (msg) => {
            const t = $('rms-toast');
            if (!t || !msg) return;
            t.textContent = String(msg);
            t.classList.add('show');
            clearTimeout(toastTimer);
            toastTimer = setTimeout(() => t.classList.remove('show'), 2600);
        };
        window.__rmsUpdatePrivPopLabel = (active, mins) => {
            const el = $('priv-state-lbl');
            if (!el) return;
            el.textContent = active ? `On (${Math.floor(mins / 60)}h ${mins % 60}m)` : 'Off';
            el.style.color = active ? 'var(--rms-green)' : '';
        };
        window.__rmsSync = (next) => {
            Object.entries(next || {}).forEach(([k, v]) => { if (v !== undefined) state[k] = v; });
            if (next && typeof next.toast === 'string' && next.toast) {
                window.__rmsShowToast(next.toast);
                delete state.toast;
            }
            syncDom();
            if (!state.nativeMixer && !inAdBreak) {
                const v = Math.max(0, Math.min(1, state.volume / 100));
                trackedMedia.forEach((el) => { el.volume = v; el.muted = state.muted; });
            }
            render();
        };

        // Shortcuts overlay built cleanly from Rust's SHORTCUTS table
        const kHost = document.createElement('div');
        kHost.id = 'rms-kbd-host';
        kHost.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;display:none;';
        const kShadow = kHost.attachShadow({ mode: 'open' });
        kShadow.innerHTML = `
            <style>
                * { box-sizing:border-box; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif; }
                .backdrop { position:fixed; inset:0; background:rgb(6 6 8 / 0.82); display:grid; place-items:center; padding:18px; pointer-events:auto; }
                .card { width:min(680px, 100%); max-height:min(82vh, 660px); overflow-y:auto; padding:20px 22px; border-radius:18px; background:oklch(0.17 0.008 260 / 0.97); border:1px solid rgb(255 255 255 / 0.14); box-shadow:0 24px 64px rgb(0 0 0 / 0.75); color:#f4f4f6; display:flex; flex-direction:column; gap:14px; }
                .head { display:flex; align-items:center; justify-content:space-between; }
                .head strong { font-size:16px; }
                .sub { font-size:12px; color:#9c9ca6; margin-top:2px; }
                .close { width:28px; height:28px; border-radius:50%; border:0; background:rgb(255 255 255 / 0.08); color:#d4d4d8; cursor:pointer; }
                .close:focus-visible { outline:2px solid #1ed760; outline-offset:2px; }
                .cols { display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); gap:12px; }
                @media (max-width:600px) { .cols { grid-template-columns:1fr; } }
                .grp { padding:12px; border-radius:12px; background:rgb(255 255 255 / 0.04); border:1px solid rgb(255 255 255 / 0.08); display:flex; flex-direction:column; gap:7px; }
                .grp-title { font-size:11px; font-weight:700; text-transform:uppercase; letter-spacing:0.06em; color:#1ed760; }
                .row { display:flex; align-items:center; justify-content:space-between; gap:10px; font-size:12px; color:#d8d8de; }
                .keys { display:inline-flex; gap:4px; flex-wrap:wrap; justify-content:flex-end; }
                kbd { padding:2px 6px; border-radius:6px; font:600 11px/1.3 ui-monospace,SFMono-Regular,Consolas,monospace; background:rgb(255 255 255 / 0.09); border:1px solid rgb(255 255 255 / 0.15); color:#fff; }
            </style>
            <div class="backdrop" id="kh-back">
                <div class="card" role="dialog" aria-label="Keyboard Shortcuts">
                    <div class="head">
                        <div><strong>Keyboard Controls &amp; Navigation</strong><div class="sub">Generated from Rust keymap • F6 cycles regions</div></div>
                        <button type="button" class="close" id="kh-close" aria-label="Close">✕</button>
                    </div>
                    ${SHORTCUTS_HTML}
                </div>
            </div>`;
        let prevFocus = null;
        const closeHelp = () => {
            if (kHost.style.display === 'none') return false;
            kHost.style.display = 'none';
            try { prevFocus?.focus?.(); } catch (_) {}
            return true;
        };
        window.__rmsToggleShortcutsHelp = () => {
            if (kHost.style.display === 'block') closeHelp();
            else { prevFocus = document.activeElement; kHost.style.display = 'block'; setTimeout(() => kShadow.getElementById('kh-close').focus(), 20); }
        };
        window.__rmsCloseShortcutsHelp = closeHelp;
        kShadow.getElementById('kh-close').addEventListener('click', closeHelp);
        kShadow.getElementById('kh-back').addEventListener('click', (e) => { if (e.target === kShadow.getElementById('kh-back')) closeHelp(); });

        root.appendChild(host);
        root.appendChild(kHost);
        render();

        // Sync Spotify's bottom-bar volume slider with the native app mixer on
        // click, drag, and mouse-wheel (never on passive hover, which previously
        // snapped volume to 0% when crossing the mute button).
        let volDragRaf = false;
        let isDraggingVol = false;
        const applySliderFromPointer = (e) => {
            if (!state.nativeMixer || inAdBreak) return;
            if (e.target instanceof Element && e.target.closest('[data-testid="volume-bar-toggle-mute-button"]')) return;
            const slider = document.querySelector('[data-testid="volume-bar"] input[type="range"]');
            if (!slider) return;
            const r = slider.getBoundingClientRect();
            if (!r.width || !r.height) return;
            const ratio = r.width >= r.height
                ? (e.clientX - r.left) / r.width
                : (r.bottom - e.clientY) / r.height;
            const vol = Math.round(Math.max(0, Math.min(1, ratio)) * 100);
            if (vol !== state.volume || state.muted) {
                state.volume = vol;
                state.muted = false;
                render();
                if (!volDragRaf) {
                    volDragRaf = true;
                    requestAnimationFrame(() => { volDragRaf = false; window.ipc?.postMessage(`volume:${state.volume}`); });
                }
            }
        };
        const watchVolumeBar = () => {
            const bar = document.querySelector('[data-testid="volume-bar"]');
            if (!bar || bar.dataset.rmsVolHook === '1') return;
            bar.dataset.rmsVolHook = '1';
            bar.addEventListener('pointerdown', (e) => {
                if (e.button !== 0) return;
                if (e.target instanceof Element && e.target.closest('[data-testid="volume-bar-toggle-mute-button"]')) return;
                isDraggingVol = true;
                applySliderFromPointer(e);
            });
            bar.addEventListener('pointermove', (e) => {
                if (!isDraggingVol || !(e.buttons & 1)) { isDraggingVol = false; return; }
                applySliderFromPointer(e);
            });
            window.addEventListener('pointerup', () => { isDraggingVol = false; });
            bar.addEventListener('wheel', (e) => {
                if (!state.nativeMixer || inAdBreak) return;
                e.preventDefault();
                const delta = e.deltaY < 0 ? 5 : -5;
                state.volume = Math.max(0, Math.min(100, state.volume + delta));
                if (state.volume > 0) state.muted = false;
                render();
                window.ipc?.postMessage(`volume:${state.volume}`);
            }, { passive: false });
            const muteBtn = bar.querySelector('[data-testid="volume-bar-toggle-mute-button"]');
            muteBtn?.addEventListener('click', (e) => {
                if (!state.nativeMixer) return;
                e.preventDefault();
                e.stopPropagation();
                window.ipc?.postMessage('mute:toggle');
            }, true);
        };
        window.__rmsWatchVolumeBar = watchVolumeBar;

        // Re-bind all HTMLMediaElements to the OS default audio sink when a
        // Bluetooth headset / speaker connects or disconnects so audio switches
        // automatically without requiring an app restart.
        let audioRebindTimer = null;
        const rebindAudioOutput = async () => {
            const mediaEls = new Set([...trackedMedia, ...document.querySelectorAll('audio, video')]);
            for (const el of mediaEls) {
                if (typeof el.setSinkId === 'function') {
                    try {
                        await el.setSinkId('default');
                    } catch (_) {
                        try { await el.setSinkId(''); } catch (_) {}
                    }
                }
            }
        };
        window.__rmsAudioDeviceChanged = () => {
            if (audioRebindTimer) clearTimeout(audioRebindTimer);
            audioRebindTimer = setTimeout(() => {
                audioRebindTimer = null;
                rebindAudioOutput();
            }, 180);
        };
        try {
            navigator.mediaDevices?.addEventListener?.('devicechange', () => {
                window.__rmsAudioDeviceChanged?.();
            });
        } catch (_) {}

        window.ipc?.postMessage('ui:ready');
    };

    // Global keyboard controls + 2D spatial navigation
    const getDeepActive = () => {
        let cur = document.activeElement;
        while (cur?.shadowRoot?.activeElement) cur = cur.shadowRoot.activeElement;
        return cur;
    };
    const isEditable = (e) => {
        for (const el of [e.composedPath?.()[0], getDeepActive(), e.target]) {
            if (!el || el.nodeType !== 1) continue;
            const cs = getComputedStyle(el);
            if (cs.display === 'none' || cs.visibility === 'hidden' || (el.offsetParent === null && cs.position !== 'fixed')) continue;
            if (el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable) return true;
            if (el.tagName === 'INPUT' && ['text', 'search', 'email', 'password', 'url', 'tel', 'number'].includes((el.type || 'text').toLowerCase())) return true;
            if (['textbox', 'searchbox', 'combobox'].includes(el.getAttribute?.('role'))) return true;
        }
        return false;
    };
    const clickBtn = (sels) => {
        for (const s of sels) {
            const el = document.querySelector(s);
            if (el && !el.disabled && el.getAttribute('aria-disabled') !== 'true') { el.click(); return true; }
        }
        return false;
    };

    window.__rmsPlayPause = () => clickBtn(['[data-testid="control-button-playpause"]', '[data-testid="now-playing-bar"] button[aria-label*="Play" i]', '[data-testid="now-playing-bar"] button[aria-label*="Pause" i]']);
    window.__rmsPause = () => { if (detectIsPlaying() === true) return window.__rmsPlayPause(); return false; };
    window.__rmsPlay = () => { if (detectIsPlaying() === false) return window.__rmsPlayPause(); return false; };
    window.__rmsNextTrack = () => clickBtn(['[data-testid="control-button-skip-forward"]', '[data-testid="now-playing-bar"] button[aria-label*="Next" i]']);
    window.__rmsPrevTrack = () => clickBtn(['[data-testid="control-button-skip-back"]', '[data-testid="now-playing-bar"] button[aria-label*="Previous" i]']);
    window.__rmsSeekRatio = (rawRatio) => {
        if (inAdBreak) return;
        const ratio = Math.max(0, Math.min(1, Number(rawRatio) || 0));
        const r = progressRange();
        if (r) {
            const min = parseFloat(r.min) || 0, max = parseFloat(r.max) || 100, step = parseFloat(r.step) || 1;
            const val = String(Math.max(min, Math.min(max, Math.round((min + (max - min) * ratio) / step) * step)));
            const prev = r.value;
            Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(r, val);
            r._valueTracker?.setValue(prev);
            r.dispatchEvent(new Event('input', { bubbles: true }));
            r.dispatchEvent(new Event('change', { bubbles: true }));
        }
    };
    window.__rmsSeekDelta = (deltaSec) => {
        const [pos, dur] = getProgress();
        if (dur && !inAdBreak) {
            window.__rmsSeekRatio((pos + deltaSec * 1000) / dur);
            return true;
        }
        return false;
    };
    window.__rmsOpenSearch = () => {
        const inp = document.querySelector('[data-testid="search-input"], input[type="search"]');
        if (inp) { inp.focus(); inp.select?.(); return; }
        document.querySelector('a[href="/search"], button[aria-label="Search"]')?.click();
        setTimeout(() => document.querySelector('[data-testid="search-input"], input[type="search"]')?.focus(), 140);
    };

    const getRegionFocusables = (sel) => {
        const root = document.querySelector(sel);
        if (!root) return [];
        return Array.from(root.querySelectorAll('a[href], button, [role="button"], [data-testid="tracklist-row"], input, [tabindex="0"]'))
            .filter((el) => !el.disabled && el.getAttribute('aria-disabled') !== 'true' && el.getBoundingClientRect().width > 0);
    };
    const detectRegion = () => {
        const a = getDeepActive();
        if (document.querySelector('#Desktop_LeftSidebar_Id')?.contains(a)) return 'sidebar';
        if (document.querySelector('[data-testid="now-playing-bar"]')?.contains(a)) return 'player';
        if (document.getElementById('rms-titlebar-host')?.shadowRoot?.contains(a)) return 'bar';
        return 'main';
    };
    window.__rmsFocusRegion = (region) => {
        if (region === 'bar') {
            if (window.__rmsSeparateBar) { window.ipc?.postMessage('nav:focus_bar'); return true; }
            document.getElementById('rms-titlebar-host')?.shadowRoot?.querySelector('#dl-btn, #shield-btn, #vol-btn')?.focus();
            return true;
        }
        const sel = region === 'sidebar' ? '#Desktop_LeftSidebar_Id'
            : (region === 'player' ? '[data-testid="now-playing-bar"]' : '#main-view main, #main-view, main');
        const list = getRegionFocusables(sel);
        const pick = region === 'player'
            ? (document.querySelector('[data-testid="control-button-playpause"]') || list[0])
            : (list.find((el) => el.getBoundingClientRect().top >= 0 && el.getBoundingClientRect().top <= window.innerHeight) || list[0]);
        pick?.focus(); pick?.scrollIntoView({ block: 'nearest' });
        return Boolean(pick);
    };
    const spatialStep = (cur, list, dir) => {
        const cr = cur.getBoundingClientRect(), cx = cr.left + cr.width / 2, cy = cr.top + cr.height / 2;
        let best = null, score = Infinity;
        for (const el of list) {
            if (el === cur) continue;
            const r = el.getBoundingClientRect(), dx = r.left + r.width / 2 - cx, dy = r.top + r.height / 2 - cy;
            if ((dir === 'ArrowRight' && dx <= 4) || (dir === 'ArrowLeft' && dx >= -4) || (dir === 'ArrowDown' && dy <= 4) || (dir === 'ArrowUp' && dy >= -4)) continue;
            const p = (dir === 'ArrowLeft' || dir === 'ArrowRight') ? Math.abs(dx) : Math.abs(dy);
            const c = (dir === 'ArrowLeft' || dir === 'ArrowRight') ? Math.abs(dy) : Math.abs(dx);
            if (p + c * 2.2 < score) { score = p + c * 2.2; best = el; }
        }
        return best;
    };

    window.addEventListener('keydown', (e) => {
        if (window.__rmsRecordingHotkey?.(e)) return;
        const k = e.key, low = k.toLowerCase(), mod = e.ctrlKey || (state.platformOs === 'macos' && e.metaKey);
        if (mod && !e.shiftKey && !e.altKey && low === 'k') { e.preventDefault(); e.stopPropagation(); (window.__rmsOpenCommandPalette || window.__rmsOpenSearch)(); return; }
        if (mod && !e.shiftKey && !e.altKey && low === 'f') { e.preventDefault(); e.stopPropagation(); window.__rmsOpenSearch(); return; }
        if (mod && !e.shiftKey && !e.altKey && low === 'm') { e.preventDefault(); e.stopPropagation(); window.ipc?.postMessage('mini:toggle'); return; }
        if (mod && e.shiftKey && !e.altKey && low === 'p') { e.preventDefault(); e.stopPropagation(); window.ipc?.postMessage('private:toggle'); return; }
        if (mod && !e.shiftKey && !e.altKey && k === '/') { e.preventDefault(); e.stopPropagation(); window.__rmsToggleShortcutsHelp?.(); return; }
        if ((e.ctrlKey || e.metaKey) && e.shiftKey && (k === 'ArrowUp' || k === 'ArrowDown')) { e.preventDefault(); e.stopPropagation(); window.ipc?.postMessage(`volume_delta:${k === 'ArrowUp' ? 5 : -5}`); return; }
        if ((e.ctrlKey || e.metaKey) && e.shiftKey && low === 'm') { e.preventDefault(); e.stopPropagation(); window.ipc?.postMessage('mute:toggle'); return; }
        if (k === 'Escape') {
            if (window.__rmsCloseTier2Overlays?.() || window.__rmsCloseShortcutsHelp?.() || window.__rmsCloseBarPopover?.()) { e.preventDefault(); e.stopPropagation(); return; }
            if (isEditable(e)) { try { getDeepActive()?.blur?.(); } catch (_) {} window.__rmsFocusRegion('main'); }
            return;
        }
        if (window.__rmsModalKey?.(e)) return;
        if (window.__rmsHandleCustomHotkey?.(e, isEditable(e))) return;
        if (k === 'F6' && !e.ctrlKey && !e.metaKey && !e.altKey) {
            e.preventDefault(); e.stopPropagation();
            const order = ['sidebar', 'main', 'player', 'bar'];
            window.__rmsFocusRegion(order[(order.indexOf(detectRegion()) + (e.shiftKey ? order.length - 1 : 1)) % order.length]);
            return;
        }
        if ((k === 'F10' && !e.ctrlKey && !e.metaKey && !e.altKey) || (e.altKey && !e.ctrlKey && !e.metaKey && low === 't')) {
            e.preventDefault(); e.stopPropagation(); window.__rmsFocusRegion('bar'); return;
        }
        if (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
            if (k === 'ArrowLeft') { e.preventDefault(); e.stopPropagation(); history.back(); return; }
            if (k === 'ArrowRight') { e.preventDefault(); e.stopPropagation(); history.forward(); return; }
            const jumps = {
                '1': { path: '/', sel: '[data-testid="home-button"], a[href="/"]' },
                '2': { path: '/search', sel: 'a[href="/search"], [data-testid="browse-button"]' },
                '3': { path: '/collection/tracks', sel: 'a[href="/collection/tracks"]' },
                '4': { path: '/genre/0JQ5DAqbMKFz6FAsUtgAab', sel: null },
                '5': { path: '/collection/playlists', sel: 'a[href="/collection/playlists"]' }
            };
            if (jumps[k]) {
                e.preventDefault(); e.stopPropagation();
                const link = jumps[k].sel ? document.querySelector(jumps[k].sel) : null;
                if (link) link.click();
                else { history.pushState({}, '', jumps[k].path); window.dispatchEvent(new PopStateEvent('popstate')); }
                setTimeout(() => window.__rmsFocusRegion('main'), 100);
                return;
            }
        }
        if (isEditable(e)) return;
        const kHost = document.getElementById('rms-kbd-host');
        if (kHost?.style.display === 'block') { if (k === '?') { e.preventDefault(); window.__rmsCloseShortcutsHelp?.(); } return; }

        const active = getDeepActive();
        if (k === ' ' && !e.ctrlKey && !e.metaKey && !e.altKey && !['checkbox', 'radio'].includes((active?.type || '').toLowerCase())) {
            e.preventDefault(); e.stopPropagation(); window.__rmsPlayPause(); return;
        }
        if (!e.ctrlKey && !e.metaKey && !e.altKey) {
            if (k === '?' || (k === '/' && e.shiftKey)) { e.preventDefault(); e.stopPropagation(); window.__rmsToggleShortcutsHelp?.(); return; }
            const actions = {
                k: () => window.__rmsPlayPause(),
                n: () => window.__rmsNextTrack(), '>': () => window.__rmsNextTrack(),
                p: () => window.__rmsPrevTrack(), '<': () => window.__rmsPrevTrack(),
                l: () => window.__rmsSeekDelta(10), ']': () => window.__rmsSeekDelta(10),
                j: () => window.__rmsSeekDelta(-10), '[': () => window.__rmsSeekDelta(-10),
                '+': () => window.ipc?.postMessage('volume_delta:5'), '=': () => window.ipc?.postMessage('volume_delta:5'),
                '-': () => window.ipc?.postMessage('volume_delta:-5'), '_': () => window.ipc?.postMessage('volume_delta:-5'),
                m: () => window.ipc?.postMessage('mute:toggle'),
                s: () => clickBtn(['[data-testid="control-button-shuffle"]', '[data-testid="now-playing-bar"] button[aria-label*="Shuffle" i]']),
                r: () => clickBtn(['[data-testid="control-button-repeat"]', '[data-testid="now-playing-bar"] button[aria-label*="Repeat" i]']),
                q: () => clickBtn(['[data-testid="control-button-queue"]', '[data-testid="now-playing-bar"] button[aria-label*="Queue" i]']),
                y: () => (window.__rmsToggleLyricsDrawer ? window.__rmsToggleLyricsDrawer() : clickBtn(['[data-testid="lyrics-button"]', '[data-testid="now-playing-bar"] button[aria-label*="Lyrics" i]'])),
                v: () => clickBtn(['[data-testid="control-button-npv"]', 'button[aria-label*="Now Playing" i]']),
                d: () => window.__rmsTriggerDownload?.(),
                b: () => window.ipc?.postMessage('shield:toggle'),
                '/': () => window.__rmsOpenSearch()
            };
            const fn = actions[low] || actions[k];
            if (fn && (!e.shiftKey || ['?', '>', '<', '+', '_'].includes(k))) { e.preventDefault(); e.stopPropagation(); fn(); return; }
            if (k >= '0' && k <= '9' && !e.shiftKey) { e.preventDefault(); e.stopPropagation(); window.__rmsSeekRatio(Number(k) / 10); return; }
            if (e.shiftKey && k === 'ArrowRight') { e.preventDefault(); e.stopPropagation(); window.__rmsSeekDelta(10); return; }
            if (e.shiftKey && k === 'ArrowLeft') { e.preventDefault(); e.stopPropagation(); window.__rmsSeekDelta(-10); return; }
            if (e.shiftKey && k === 'ArrowUp') { e.preventDefault(); e.stopPropagation(); window.ipc?.postMessage('volume_delta:5'); return; }
            if (e.shiftKey && k === 'ArrowDown') { e.preventDefault(); e.stopPropagation(); window.ipc?.postMessage('volume_delta:-5'); return; }
        }
        if (mod && !e.shiftKey && !e.altKey) {
            if (k === 'ArrowRight') { e.preventDefault(); e.stopPropagation(); window.__rmsNextTrack(); return; }
            if (k === 'ArrowLeft') { e.preventDefault(); e.stopPropagation(); window.__rmsPrevTrack(); return; }
            if (k === 'ArrowUp' || k === 'ArrowDown') { e.preventDefault(); e.stopPropagation(); window.ipc?.postMessage(`volume_delta:${k === 'ArrowUp' ? 5 : -5}`); return; }
        }
        if (!e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && active && active !== document.body && active !== document.documentElement
            && active.type !== 'range' && active.getAttribute?.('role') !== 'slider'
            && !active.closest?.('[role="menu"], [role="listbox"], [role="dialog"], [aria-modal="true"]')
            && ['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(k)) {
            const region = detectRegion();
            if (region === 'bar') return;
            const sel = region === 'sidebar' ? '#Desktop_LeftSidebar_Id'
                : (region === 'player' ? '[data-testid="now-playing-bar"]' : '#main-view main, #main-view, main');
            const list = getRegionFocusables(sel);
            if (!list.length || !list.includes(active)) return;
            const next = spatialStep(active, list, k);
            if (next) { e.preventDefault(); e.stopPropagation(); next.focus(); next.scrollIntoView({ block: 'nearest' }); }
        }
    }, true);

    const onReady = () => {
        injectStyle(); syncDom(); mountTitlebar(); handleAdPlayback(); syncPlaybackState();
        window.__rmsWatchVolumeBar?.();
        document.querySelectorAll('img').forEach(optimizeImg);
        inspectAccountDom();

        let syncTimer = null;
        const scheduleSync = () => {
            if (syncTimer) return;
            syncTimer = setTimeout(() => {
                syncTimer = null;
                if (!document.getElementById('rms-titlebar-host')) mountTitlebar();
                window.__rmsWatchVolumeBar?.();
                handleAdPlayback(); syncPlaybackState(); inspectAccountDom(); syncDom();
            }, 100);
        };

        new MutationObserver((mutations) => {
            window.__rmsRowsChanged?.(mutations);
            for (const m of mutations) {
                if (m.type === 'attributes' && m.target.tagName === 'IMG') optimizeImg(m.target);
                else m.addedNodes?.forEach((n) => {
                    if (n.nodeType !== 1) return;
                    if (n.tagName === 'IMG') optimizeImg(n);
                    else n.querySelectorAll?.('img').forEach(optimizeImg);
                });
            }
            scheduleSync();
        }).observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ['aria-label', 'src', 'srcset', 'href', 'value', 'max'] });
        // Recovery sample for hosts that only update the slider's value property.
        setInterval(() => {
            if (state.playing || detectIsPlaying() === true) syncPlaybackState();
        }, 1000);
        window.addEventListener('popstate', () => { syncDom(); setTimeout(syncDom, 150); });
    };

    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', onReady, { once: true });
    else onReady();
    injectStyle(); syncDom();
})();
