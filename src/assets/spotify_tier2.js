// RustMySpotify Tier 2 Frontend Module
// Command Palette (Ctrl+K), Keyless Word-by-Word Lyrics + PNG Share Card,
// AI-Artist Badges/Auto-Skip + 30-Day Snooze, Live Hotkey Customizer, and Stats/Wrapped.
(() => {
    if (window.__rmsTier2Init) return;
    window.__rmsTier2Init = true;

    const t2 = {
        privateSession: false,
        privateMins: 0,
        discordEnabled: true,
        discordHasId: false,
        discordConnected: false,
        toastsEnabled: true,
        romanizeEnabled: true,
        miniActive: false,
        miniMode: 'strip',
        hotkeys: [],
        filters: { mode: 'mark', aiArtists: [], snoozedArtists: [], snoozedTracks: [], snoozeList: [] },
        aiSet: new Set(),
        snoozeArtistSet: new Set(),
        snoozeTrackSet: new Set(),
    };

    let currentTrack = { trackId: '', title: '', artist: '', album: '', artUrl: '', posMs: 0, durMs: 0, playing: false, isAd: false, artistIds: [] };
    let lyricsState = { trackKey: '', loading: false, payload: null, fetchedForKey: '' };
    let statsData = null;
    let lastAutoSkipKey = '';
    let recordingTarget = null; // { scope, id, btn }
    let paletteOpen = false;
    let lyricsOpen = false;
    let statsOpen = false;

    const extractSpotifyId = (href, kind) => {
        if (!href) return '';
        const re = new RegExp(`/${kind}/([A-Za-z0-9]{22})`);
        const m = href.match(re);
        return m ? m[1] : '';
    };

    const readProgressMs = () => {
        const inp = document.querySelector('[data-testid="playback-progressbar"] input[type="range"], [data-testid="progress-bar"] input[type="range"]');
        if (!inp) return [0, 0];
        let min = parseFloat(inp.min) || 0;
        let max = parseFloat(inp.max) || 0;
        let cur = parseFloat(inp.value) || 0;
        if (max <= min) return [0, 0];
        // Spotify typically exposes milliseconds (e.g. 210000); handle seconds defensively
        const scale = max > 0 && max < 3600 ? 1000 : 1;
        return [Math.max(0, Math.round((cur - min) * scale)), Math.max(0, Math.round((max - min) * scale))];
    };

    const collectTrackMeta = () => {
        const isAd = Boolean(window.__rmsInAdBreak?.());
        const md = navigator.mediaSession?.metadata;
        let title = (md?.title || '').trim();
        let artist = (md?.artist || '').trim();
        let album = (md?.album || '').trim();
        if (!title) {
            title = (document.querySelector('[data-testid="context-item-link"]')?.textContent || '').trim();
        }
        if (!artist) {
            artist = Array.from(document.querySelectorAll('[data-testid="context-item-info-artist"] a, [data-testid="context-item-info-subtitles"] a'))
                .map((a) => (a.textContent || '').trim()).filter(Boolean).join(', ');
        }
        let artUrl = '';
        if (md?.artwork?.length) {
            let bestW = -1;
            for (const item of md.artwork) {
                const w = parseInt(String(item.sizes || '0'), 10) || 0;
                if (item.src && w >= bestW) { bestW = w; artUrl = item.src; }
            }
        }
        if (!artUrl) {
            artUrl = document.querySelector('[data-testid="now-playing-widget"] img')?.getAttribute('src') || '';
        }
        if (artUrl.startsWith('http://')) artUrl = 'https://' + artUrl.slice(7);

        const trackHref = document.querySelector('[data-testid="now-playing-widget"] a[href*="/track/"], a[data-testid="context-item-link"][href*="/track/"]')?.getAttribute('href') || '';
        const trackId = extractSpotifyId(trackHref, 'track');
        const artistIds = Array.from(new Set(
            Array.from(document.querySelectorAll('[data-testid="now-playing-widget"] a[href*="/artist/"]'))
                .map((a) => extractSpotifyId(a.getAttribute('href') || '', 'artist'))
                .filter(Boolean)
        ));
        const [posMs, durMs] = readProgressMs();
        const playing = Boolean(window.__rmsState?.playing);
        return { trackId, title, artist, album, artUrl, posMs, durMs, playing, isAd, artistIds };
    };

    let lastSentTrackSig = '';
    let lastTickEmit = 0;
    const sanitizeField = (s) => String(s || '').replace(/[\t\r\n]/g, ' ').trim();

    window.__rmsOnTrackTick = () => {
        const m = collectTrackMeta();
        currentTrack = m;
        const sig = `${m.trackId}|${m.title}|${m.artist}|${m.playing ? 1 : 0}|${m.isAd ? 1 : 0}`;
        const now = performance.now();
        if (sig !== lastSentTrackSig || (m.playing && now - lastTickEmit >= 850)) {
            lastSentTrackSig = sig;
            lastTickEmit = now;
            const msg = `track:${[
                sanitizeField(m.trackId),
                sanitizeField(m.title),
                sanitizeField(m.artist),
                sanitizeField(m.album),
                sanitizeField(m.artUrl),
                m.posMs,
                m.durMs,
                m.playing ? 1 : 0,
                m.isAd ? 1 : 0,
                m.artistIds.join(','),
            ].join('\t')}`;
            window.ipc?.postMessage(msg);
        }
        maybeAutoSkipFiltered(m);
        applyDomContentFilters();
        if (lyricsOpen && m.title && lyricsState.fetchedForKey !== (m.trackId || `${m.title}|${m.artist}`)) {
            lyricsState.fetchedForKey = m.trackId || `${m.title}|${m.artist}`;
            window.ipc?.postMessage('lyrics:fetch');
        }
    };

    // --- AI Blocklist & 30-Day Snooze DOM Engine ---
    const ensureFilterStyles = () => {
        if (document.getElementById('rms-tier2-filter-css')) return;
        const s = document.createElement('style');
        s.id = 'rms-tier2-filter-css';
        s.textContent = `
            [data-rms-filtered="1"] { display: none !important; }
            .rms-ai-badge {
                display: inline-flex; align-items: center; margin-left: 6px; padding: 1px 6px;
                border-radius: 999px; font-size: 10px; font-weight: 700; letter-spacing: 0.04em;
                background: rgb(255 110 80 / 0.16); color: oklch(0.78 0.14 30);
                border: 1px solid rgb(255 110 80 / 0.30); vertical-align: middle; line-height: 1.4;
            }
            .rms-ai-badge.snoozed {
                background: rgb(255 200 60 / 0.14); color: oklch(0.84 0.14 85);
                border-color: rgb(255 200 60 / 0.28);
            }
        `;
        (document.head || document.documentElement)?.appendChild(s);
    };

    const maybeAutoSkipFiltered = (m) => {
        if (!m.playing || m.isAd || !m.title) return;
        const tSnoozed = m.trackId && t2.snoozeTrackSet.has(m.trackId);
        const aSnoozed = m.artistIds.some((id) => t2.snoozeArtistSet.has(id));
        const aBlocked = t2.filters.mode === 'hide' && m.artistIds.some((id) => t2.aiSet.has(id));
        if (!(tSnoozed || aSnoozed || aBlocked)) return;
        const key = m.trackId || `${m.title}|${m.artist}`;
        if (lastAutoSkipKey === key) return;
        lastAutoSkipKey = key;
        setTimeout(() => {
            window.__rmsNextTrack?.();
            window.__rmsShowToast?.(tSnoozed || aSnoozed ? 'Skipped 30-day snoozed track' : 'Skipped AI-filtered artist');
        }, 320);
    };

    const applyDomContentFilters = () => {
        ensureFilterStyles();
        const hideMode = t2.filters.mode === 'hide';
        const rows = document.querySelectorAll('[data-testid="tracklist-row"], [data-testid="card"]');
        for (const row of rows) {
            const trackLink = row.querySelector('a[href*="/track/"]');
            const tid = extractSpotifyId(trackLink?.getAttribute('href') || '', 'track');
            const artistLinks = Array.from(row.querySelectorAll('a[href*="/artist/"]'));
            let isAi = false;
            let isSnoozed = tid ? t2.snoozeTrackSet.has(tid) : false;
            for (const a of artistLinks) {
                const aid = extractSpotifyId(a.getAttribute('href') || '', 'artist');
                if (!aid) continue;
                if (t2.aiSet.has(aid)) isAi = true;
                if (t2.snoozeArtistSet.has(aid)) isSnoozed = true;
            }
            const shouldHide = isSnoozed || (hideMode && isAi);
            if (shouldHide) {
                row.dataset.rmsFiltered = '1';
            } else if (row.dataset.rmsFiltered) {
                delete row.dataset.rmsFiltered;
            }
            const badgeHost = row.querySelector('[data-testid="internal-track-link"], a[href*="/track/"]')?.parentElement;
            if (badgeHost) {
                let badge = badgeHost.querySelector(':scope > .rms-ai-badge');
                if (!shouldHide && ((t2.filters.mode === 'mark' && isAi) || isSnoozed)) {
                    if (!badge) {
                        badge = document.createElement('span');
                        badge.className = 'rms-ai-badge';
                        badgeHost.appendChild(badge);
                    }
                    badge.classList.toggle('snoozed', isSnoozed);
                    badge.textContent = isSnoozed ? 'Snoozed' : 'AI';
                } else if (badge) {
                    badge.remove();
                }
            }
        }
    };

    // --- Helper for shared OKLCH design tokens in Shadow DOM ---
    const SHARED_SHADOW_CSS = `
        * { box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }
        :host { --bg0: oklch(0.14 0.01 250); --bg1: oklch(0.18 0.012 250); --bg2: oklch(0.24 0.014 250); --border: rgb(255 255 255 / 0.12); --text: oklch(0.96 0.005 250); --muted: oklch(0.70 0.01 250); --accent: oklch(0.78 0.20 148); }
        button { font: inherit; color: inherit; cursor: pointer; }
        button:focus-visible, input:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
    `;

    // --- 1. Ctrl+K Command Palette ---
    const cmdHost = document.createElement('div');
    cmdHost.id = 'rms-cmd-host';
    cmdHost.style.cssText = 'position:fixed;inset:0;z-index:2147483647;display:none;';
    const cmdShadow = cmdHost.attachShadow({ mode: 'open' });
    cmdShadow.innerHTML = `
        <style>${SHARED_SHADOW_CSS}
            .backdrop { position: fixed; inset: 0; height: 100dvh; background: rgb(5 6 9 / 0.72); backdrop-filter: blur(8px); display: flex; align-items: flex-start; justify-content: center; padding: 10dvh 16px 24px; }
            .box { width: min(600px, 100%); max-height: 76dvh; border-radius: 18px; padding: 8px; background: var(--bg1); border: 1px solid var(--border); box-shadow: 0 28px 72px rgb(0 0 0 / 0.78); display: flex; flex-direction: column; gap: 6px; color: var(--text); }
            .inp-wrap { display: flex; align-items: center; gap: 10px; padding: 8px 12px; border-radius: 10px; background: var(--bg0); border: 1px solid rgb(255 255 255 / 0.08); }
            .inp-wrap svg { width: 16px; height: 16px; stroke: var(--muted); fill: none; stroke-width: 1.9; flex: none; }
            input { width: 100%; border: 0; background: transparent; color: var(--text); font-size: 14px; outline: none; }
            .list { overflow-y: auto; display: flex; flex-direction: column; gap: 3px; padding: 2px; }
            .item { display: flex; align-items: center; justify-content: space-between; gap: 10px; width: 100%; text-align: left; border: 0; border-radius: 10px; padding: 9px 12px; background: transparent; color: var(--text); font-size: 13px; }
            .item[aria-selected="true"], .item:hover { background: var(--bg2); }
            .item .left { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
            .item .title { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
            .item .sub { font-size: 11px; color: var(--muted); }
            .kbd { font: 600 11px ui-monospace, Consolas, monospace; padding: 2px 7px; border-radius: 6px; background: rgb(255 255 255 / 0.08); border: 1px solid rgb(255 255 255 / 0.12); color: var(--muted); white-space: nowrap; }
            .inline-prompt { display: none; padding: 10px; border-radius: 10px; background: var(--bg0); border: 1px solid var(--border); gap: 8px; flex-direction: column; }
            .inline-prompt.open { display: flex; }
            .btn-row { display: flex; gap: 8px; justify-content: flex-end; }
            .act-btn { border: 0; border-radius: 8px; padding: 6px 12px; font-size: 12px; font-weight: 600; background: var(--bg2); }
            .act-btn.primary { background: var(--accent); color: oklch(0.14 0.01 250); }
        </style>
        <div class="backdrop" id="cmd-back">
            <div class="box" role="dialog" aria-label="Command Palette">
                <div class="inp-wrap">
                    <svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>
                    <input id="cmd-inp" type="text" placeholder="Type a command or search Spotify..." autocomplete="off" />
                </div>
                <div class="inline-prompt" id="discord-id-prompt">
                    <div style="font-size:12px;color:var(--muted)">Enter your Discord Application Client ID (from discord.com/developers/applications)</div>
                    <input id="discord-id-inp" type="text" placeholder="e.g. 123456789012345678" style="padding:7px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg1)" />
                    <div class="btn-row">
                        <button type="button" class="act-btn" id="discord-id-cancel">Cancel</button>
                        <button type="button" class="act-btn primary" id="discord-id-save">Save App ID</button>
                    </div>
                </div>
                <div class="list" id="cmd-list" role="listbox"></div>
            </div>
        </div>`;

    const cmdInp = cmdShadow.getElementById('cmd-inp');
    const cmdList = cmdShadow.getElementById('cmd-list');
    const idPrompt = cmdShadow.getElementById('discord-id-prompt');
    const idInp = cmdShadow.getElementById('discord-id-inp');
    let filteredCmds = [];
    let selectedCmdIdx = 0;

    const getPaletteCommands = (q) => {
        const base = [
            { id: 'lyrics', title: 'Word-by-Word Lyrics Drawer', sub: 'Keyless synced karaoke + romanization + 1080px PNG Share Card', kbd: 'Y', run: () => window.__rmsToggleLyricsDrawer() },
            { id: 'mini', title: t2.miniActive ? 'Close Mini Player' : 'Open Mini Player', sub: `Compact floating bar (mode: ${t2.miniMode})`, kbd: 'Ctrl+M', run: () => window.ipc?.postMessage('mini:toggle') },
            { id: 'mini_cycle', title: 'Cycle Mini Player Mode', sub: `Current: ${t2.miniMode} (Strip -> Square -> Wide)`, kbd: '', run: () => { const ord = ['strip', 'square', 'wide']; window.ipc?.postMessage('mini:mode:' + ord[(ord.indexOf(t2.miniMode) + 1) % 3]); } },
            { id: 'stats', title: 'Listening Stats & Year Review', sub: 'All-time minutes, 24x7 heatmap, and 1080px Wrapped PNG card', kbd: '', run: () => window.__rmsOpenStats('year') },
            { id: 'private', title: t2.privateSession ? 'End Private Session' : 'Start Private Session (6h)', sub: t2.privateSession ? `Active (${Math.floor(t2.privateMins / 60)}h ${t2.privateMins % 60}m left) — pauses Discord & Stats` : 'Listen privately for 6 hours (gates Discord RPC & Stats)', kbd: 'Ctrl+Shift+P', run: () => window.ipc?.postMessage('private:toggle') },
            { id: 'discord_toggle', title: `Discord Rich Presence: ${t2.discordEnabled ? 'On' : 'Off'}`, sub: t2.discordConnected ? 'Connected to Discord IPC pipe' : (t2.discordHasId ? 'Enabled (waiting for Discord)' : 'Requires Discord Application ID'), kbd: '', run: () => window.ipc?.postMessage('discord:toggle') },
            { id: 'discord_id', title: 'Configure Discord Application ID...', sub: t2.discordHasId ? 'Client ID saved — click to update or clear' : 'Paste your Discord Developer Application ID', kbd: '', stayOpen: true, run: () => { idPrompt.classList.add('open'); setTimeout(() => idInp.focus(), 20); } },
            { id: 'ai_cycle', title: `AI-Artist Filter: ${t2.filters.mode.toUpperCase()}`, sub: 'Cycle Off -> Mark ([AI] badges) -> Hide (hide + auto-skip)', kbd: '', run: () => window.ipc?.postMessage('aifilter:cycle') },
            { id: 'snooze_track', title: 'Snooze Current Track for 30 Days', sub: currentTrack.trackId ? `${currentTrack.title} — ${currentTrack.artist}` : 'Start a track with a Spotify ID first', kbd: '', run: () => { if (currentTrack.trackId) window.ipc?.postMessage(`snooze:track:${currentTrack.trackId}\t${sanitizeField(currentTrack.title)}`); else window.__rmsShowToast?.('No track ID detected'); } },
            { id: 'snooze_artist', title: 'Snooze Current Artist for 30 Days', sub: currentTrack.artistIds[0] ? currentTrack.artist : 'No artist ID detected', kbd: '', run: () => { if (currentTrack.artistIds[0]) window.ipc?.postMessage(`snooze:artist:${currentTrack.artistIds[0]}\t${sanitizeField(currentTrack.artist)}`); else window.__rmsShowToast?.('No artist ID detected'); } },
            { id: 'manage_snooze', title: `Manage 30-Day Snoozes (${t2.filters.snoozeList?.length || 0})`, sub: 'View or remove active snoozed tracks & artists', kbd: '', run: () => window.__rmsOpenStats('snoozes') },
            { id: 'toasts', title: `Smart Song Toasts: ${t2.toastsEnabled ? 'On' : 'Off'}`, sub: 'Desktop notifications when occluded/minimized', kbd: '', run: () => window.ipc?.postMessage('toasts:toggle') },
            { id: 'romanize', title: `Lyric Romanization: ${t2.romanizeEnabled ? 'On' : 'Off'}`, sub: 'Hangul, Japanese Kana, and Cyrillic reading guides', kbd: '', run: () => window.ipc?.postMessage('romanize:toggle') },
            { id: 'hotkeys', title: 'Keyboard Controls & Global Hotkey Editor', sub: 'Rebind local shortcuts and Windows global hotkeys', kbd: '?', run: () => window.__rmsToggleShortcutsHelp?.() },
            { id: 'shield', title: 'Toggle Brave Ad Shield', sub: 'Enable/disable audio & banner ad blocking', kbd: 'B', run: () => window.ipc?.postMessage('shield:toggle') },
            { id: 'playpause', title: 'Play / Pause', sub: 'Toggle playback', kbd: 'Space', run: () => window.__rmsPlayPause?.() },
            { id: 'next', title: 'Next Track', sub: 'Skip forward', kbd: 'N', run: () => window.__rmsNextTrack?.() },
            { id: 'prev', title: 'Previous Track', sub: 'Skip backward', kbd: 'P', run: () => window.__rmsPrevTrack?.() },
            { id: 'mute', title: 'Mute / Unmute App', sub: 'Native audio session mute', kbd: 'M', run: () => window.ipc?.postMessage('mute:toggle') },
            { id: 'download', title: 'Download Current via spotdl', sub: 'Download playing track / page URL', kbd: 'D', run: () => window.__rmsTriggerDownload?.() },
        ];

        const query = (q || '').trim().toLowerCase();
        let list = base.filter((item) => !query || item.title.toLowerCase().includes(query) || item.sub.toLowerCase().includes(query));
        if (query) {
            list.push({
                id: 'spotify_search',
                title: `Search Spotify for “${q.trim()}”`,
                sub: 'Jump straight to Spotify Web search results',
                kbd: 'Enter',
                run: () => {
                    window.__rmsOpenSearch?.();
                    setTimeout(() => {
                        const sinp = document.querySelector('[data-testid="search-input"], input[type="search"]');
                        if (sinp) {
                            const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
                            setter?.call(sinp, q.trim());
                            sinp.dispatchEvent(new Event('input', { bubbles: true }));
                        }
                    }, 220);
                },
            });
        }
        return list;
    };

    const renderPaletteList = () => {
        filteredCmds = getPaletteCommands(cmdInp.value);
        selectedCmdIdx = Math.max(0, Math.min(selectedCmdIdx, filteredCmds.length - 1));
        cmdList.textContent = '';
        filteredCmds.forEach((item, idx) => {
            const btn = document.createElement('button');
            btn.type = 'button';
            btn.className = 'item';
            btn.setAttribute('aria-selected', idx === selectedCmdIdx ? 'true' : 'false');
            const left = document.createElement('div');
            left.className = 'left';
            const t = document.createElement('div');
            t.className = 'title';
            t.textContent = item.title;
            const s = document.createElement('div');
            s.className = 'sub';
            s.textContent = item.sub;
            left.appendChild(t);
            left.appendChild(s);
            btn.appendChild(left);
            if (item.kbd) {
                const k = document.createElement('span');
                k.className = 'kbd';
                k.textContent = item.kbd;
                btn.appendChild(k);
            }
            btn.addEventListener('click', () => runPaletteIdx(idx));
            cmdList.appendChild(btn);
        });
    };

    const runPaletteIdx = (idx) => {
        const item = filteredCmds[idx];
        if (!item) return;
        if (!item.stayOpen) closeCommandPalette();
        item.run();
    };

    const closeCommandPalette = () => {
        if (!paletteOpen) return false;
        paletteOpen = false;
        idPrompt.classList.remove('open');
        cmdHost.style.display = 'none';
        return true;
    };

    window.__rmsOpenCommandPalette = () => {
        closeLyricsDrawer();
        closeStatsOverlay();
        paletteOpen = true;
        cmdHost.style.display = 'block';
        cmdInp.value = '';
        selectedCmdIdx = 0;
        idPrompt.classList.remove('open');
        renderPaletteList();
        setTimeout(() => cmdInp.focus(), 15);
    };

    cmdInp.addEventListener('input', () => { selectedCmdIdx = 0; renderPaletteList(); });
    cmdInp.addEventListener('keydown', (e) => {
        if (e.key === 'ArrowDown') { e.preventDefault(); selectedCmdIdx = (selectedCmdIdx + 1) % Math.max(1, filteredCmds.length); renderPaletteList(); cmdList.children[selectedCmdIdx]?.scrollIntoView({ block: 'nearest' }); }
        else if (e.key === 'ArrowUp') { e.preventDefault(); selectedCmdIdx = (selectedCmdIdx - 1 + filteredCmds.length) % Math.max(1, filteredCmds.length); renderPaletteList(); cmdList.children[selectedCmdIdx]?.scrollIntoView({ block: 'nearest' }); }
        else if (e.key === 'Enter') { e.preventDefault(); runPaletteIdx(selectedCmdIdx); }
    });
    cmdShadow.getElementById('cmd-back').addEventListener('click', (e) => { if (e.target.id === 'cmd-back') closeCommandPalette(); });
    cmdShadow.getElementById('discord-id-cancel').addEventListener('click', () => { idPrompt.classList.remove('open'); cmdInp.focus(); });
    cmdShadow.getElementById('discord-id-save').addEventListener('click', () => {
        const val = idInp.value.trim();
        window.ipc?.postMessage(`discord:set_id:${val}`);
        closeCommandPalette();
    });

    // --- 2. Keyless Word-by-Word Lyrics Drawer & 1080px Share Card ---
    const lyrHost = document.createElement('div');
    lyrHost.id = 'rms-lyrics-host';
    lyrHost.style.cssText = 'position:fixed;inset:0;z-index:2147483647;display:none;';
    const lyrShadow = lyrHost.attachShadow({ mode: 'open' });
    lyrShadow.innerHTML = `
        <style>${SHARED_SHADOW_CSS}
            .backdrop { position: fixed; inset: 0; height: 100dvh; background: rgb(5 6 9 / 0.65); backdrop-filter: blur(8px); display: flex; justify-content: flex-end; padding: 14px; }
            .drawer { width: min(490px, 100%); height: 100%; border-radius: 18px; padding: 16px; background: linear-gradient(160deg in oklch, oklch(0.18 0.025 250 / 0.98), oklch(0.14 0.012 250 / 0.98)); border: 1px solid var(--border); box-shadow: 0 24px 64px rgb(0 0 0 / 0.75); color: var(--text); display: flex; flex-direction: column; gap: 12px; }
            .head { display: flex; justify-content: space-between; align-items: flex-start; gap: 10px; }
            .track-title { font-size: 16px; font-weight: 700; }
            .track-sub { font-size: 12px; color: var(--muted); margin-top: 2px; }
            .toolbar { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
            .chip { border: 1px solid var(--border); border-radius: 999px; background: rgb(255 255 255 / 0.06); padding: 4px 10px; font-size: 11px; font-weight: 600; color: var(--text); }
            .chip:hover { background: var(--bg2); }
            .chip.on { background: rgb(30 215 96 / 0.16); color: var(--accent); border-color: rgb(30 215 96 / 0.35); }
            .lines { flex: 1; overflow-y: auto; display: flex; flex-direction: column; gap: 10px; padding: 8px 4px; scroll-behavior: smooth; mask-image: linear-gradient(180deg, transparent, black 6% 94%, transparent); }
            .line { border: 0; text-align: left; background: transparent; padding: 8px 10px; border-radius: 10px; color: oklch(0.68 0.01 250); font-size: 18px; font-weight: 600; line-height: 1.35; transition: color 140ms ease, background 140ms ease, transform 140ms ease; }
            .line:hover { background: rgb(255 255 255 / 0.05); color: var(--text); }
            .line.active { color: oklch(0.98 0 0); background: rgb(255 255 255 / 0.07); }
            .line.sel { box-shadow: inset 0 0 0 1px var(--accent); }
            .word { transition: color 90ms linear; color: inherit; }
            .word.sung { color: var(--accent); }
            .rom { font-size: 12px; font-weight: 500; color: var(--muted); margin-top: 3px; }
            .share-modal { display: none; flex-direction: column; gap: 10px; padding: 10px; border-radius: 12px; background: var(--bg0); border: 1px solid var(--border); }
            .share-modal.open { display: flex; }
            .share-modal canvas { width: 100%; max-height: 260px; object-fit: contain; border-radius: 8px; }
        </style>
        <div class="backdrop" id="lyr-back">
            <div class="drawer" role="dialog" aria-label="Word-by-Word Lyrics">
                <div class="head">
                    <div style="min-width:0">
                        <div class="track-title" id="lyr-title">No track playing</div>
                        <div class="track-sub" id="lyr-sub">Keyless lyrics waterfall</div>
                    </div>
                    <button type="button" class="chip" id="lyr-close" aria-label="Close">✕</button>
                </div>
                <div class="toolbar">
                    <button type="button" class="chip" id="lyr-rom">Rom: On</button>
                    <button type="button" class="chip" id="lyr-minus">-250ms</button>
                    <span class="chip" id="lyr-off" style="cursor:default">0ms</span>
                    <button type="button" class="chip" id="lyr-plus">+250ms</button>
                    <button type="button" class="chip" id="lyr-refresh">Refresh</button>
                    <button type="button" class="chip on" id="lyr-share">Share Card PNG</button>
                </div>
                <div class="share-modal" id="share-box">
                    <canvas id="share-canvas" width="1080" height="1080"></canvas>
                    <div style="display:flex;gap:8px;justify-content:space-between;align-items:center">
                        <span style="font-size:11px;color:var(--muted)">1080×1080 Share Card (click lines to customize)</span>
                        <div style="display:flex;gap:6px">
                            <button type="button" class="chip" id="share-close">Hide</button>
                            <button type="button" class="chip" id="share-copy">Copy PNG</button>
                            <button type="button" class="chip on" id="share-dl">Download PNG</button>
                        </div>
                    </div>
                </div>
                <div class="lines" id="lyr-lines"></div>
            </div>
        </div>`;

    const lyrLinesEl = lyrShadow.getElementById('lyr-lines');
    const shareBox = lyrShadow.getElementById('share-box');
    const shareCanvas = lyrShadow.getElementById('share-canvas');
    let selectedShareIndices = new Set();
    let activeLineIdx = -1;
    let rafHandle = 0;

    const closeLyricsDrawer = () => {
        if (!lyricsOpen) return false;
        lyricsOpen = false;
        lyrHost.style.display = 'none';
        cancelAnimationFrame(rafHandle);
        return true;
    };

    window.__rmsToggleLyricsDrawer = () => {
        if (lyricsOpen) { closeLyricsDrawer(); return; }
        closeCommandPalette();
        closeStatsOverlay();
        lyricsOpen = true;
        lyrHost.style.display = 'block';
        renderLyricsView();
        const key = currentTrack.trackId || `${currentTrack.title}|${currentTrack.artist}`;
        if (currentTrack.title && lyricsState.fetchedForKey !== key) {
            lyricsState.fetchedForKey = key;
            lyricsState.loading = true;
            renderLyricsView();
            window.ipc?.postMessage('lyrics:fetch');
        }
        startKaraokeLoop();
    };

    const renderLyricsView = () => {
        lyrShadow.getElementById('lyr-title').textContent = currentTrack.title || 'No track playing';
        const p = lyricsState.payload;
        const srcLabel = p ? `Source: ${p.source}${p.wordSynced ? ' (word-by-word)' : (p.synced ? ' (synced)' : ' (plain)')}` : (lyricsState.loading ? 'Searching betterlyrics -> apple -> lrclib -> netease...' : 'Lyrics unavailable');
        lyrShadow.getElementById('lyr-sub').textContent = currentTrack.artist ? `${currentTrack.artist} • ${srcLabel}` : srcLabel;
        const romBtn = lyrShadow.getElementById('lyr-rom');
        romBtn.textContent = `Rom: ${t2.romanizeEnabled ? 'On' : 'Off'}`;
        romBtn.classList.toggle('on', t2.romanizeEnabled);
        lyrShadow.getElementById('lyr-off').textContent = `${p?.offsetMs || 0}ms`;

        lyrLinesEl.textContent = '';
        activeLineIdx = -1;
        if (!p || !p.lines?.length) {
            const empty = document.createElement('div');
            empty.style.cssText = 'color:var(--muted);font-size:13px;padding:18px 8px;';
            empty.textContent = lyricsState.loading ? 'Fetching word-by-word lyrics...' : 'No synced lyrics found for this track yet.';
            lyrLinesEl.appendChild(empty);
            return;
        }
        p.lines.forEach((line, idx) => {
            const btn = document.createElement('button');
            btn.type = 'button';
            btn.className = 'line';
            btn.dataset.idx = String(idx);
            if (selectedShareIndices.has(idx)) btn.classList.add('sel');
            const lineWrap = document.createElement('div');
            if (line.words && line.words.length) {
                line.words.forEach((w) => {
                    const sp = document.createElement('span');
                    sp.className = 'word';
                    sp.dataset.start = String(w.startMs);
                    sp.dataset.end = String(w.endMs);
                    sp.textContent = w.text;
                    lineWrap.appendChild(sp);
                });
            } else {
                lineWrap.textContent = line.text;
            }
            btn.appendChild(lineWrap);
            if (t2.romanizeEnabled && line.rom) {
                const rom = document.createElement('div');
                rom.className = 'rom';
                rom.textContent = line.rom;
                btn.appendChild(rom);
            }
            btn.addEventListener('click', (e) => {
                if (shareBox.classList.contains('open') || e.shiftKey) {
                    if (selectedShareIndices.has(idx)) selectedShareIndices.delete(idx);
                    else if (selectedShareIndices.size < 4) selectedShareIndices.add(idx);
                    btn.classList.toggle('sel', selectedShareIndices.has(idx));
                    if (shareBox.classList.contains('open')) drawLyricShareCard();
                    return;
                }
                if (p.synced && currentTrack.durMs > 0) {
                    const ratio = Math.max(0, Math.min(1, (line.startMs - (p.offsetMs || 0)) / currentTrack.durMs));
                    window.__rmsSeekRatio?.(ratio);
                }
            });
            lyrLinesEl.appendChild(btn);
        });
    };

    const startKaraokeLoop = () => {
        cancelAnimationFrame(rafHandle);
        const step = () => {
            if (!lyricsOpen) return;
            const p = lyricsState.payload;
            if (p && p.synced && p.lines?.length) {
                const [posMs] = readProgressMs();
                const tMs = posMs + (p.offsetMs || 0);
                let foundIdx = -1;
                for (let i = 0; i < p.lines.length; i++) {
                    if (tMs >= p.lines[i].startMs) foundIdx = i;
                    else break;
                }
                if (foundIdx !== activeLineIdx) {
                    if (activeLineIdx >= 0) lyrLinesEl.children[activeLineIdx]?.classList.remove('active');
                    activeLineIdx = foundIdx;
                    if (activeLineIdx >= 0) {
                        const row = lyrLinesEl.children[activeLineIdx];
                        row?.classList.add('active');
                        row?.scrollIntoView({ block: 'center', behavior: 'smooth' });
                    }
                }
                if (activeLineIdx >= 0) {
                    const activeRow = lyrLinesEl.children[activeLineIdx];
                    activeRow?.querySelectorAll('.word').forEach((sp) => {
                        const ws = Number(sp.dataset.start);
                        sp.classList.toggle('sung', tMs >= ws);
                    });
                }
            }
            rafHandle = requestAnimationFrame(step);
        };
        rafHandle = requestAnimationFrame(step);
    };

    const drawLyricShareCard = async () => {
        const ctx = shareCanvas.getContext('2d');
        const W = 1080, H = 1080;
        const grad = ctx.createLinearGradient(0, 0, W, H);
        grad.addColorStop(0, '#121822');
        grad.addColorStop(0.55, '#19222d');
        grad.addColorStop(1, '#0e1116');
        ctx.fillStyle = grad;
        ctx.fillRect(0, 0, W, H);

        // Soft radial accent glow
        const rad = ctx.createRadialGradient(840, 220, 40, 840, 220, 640);
        rad.addColorStop(0, 'rgba(30, 215, 96, 0.22)');
        rad.addColorStop(1, 'rgba(30, 215, 96, 0)');
        ctx.fillStyle = rad;
        ctx.fillRect(0, 0, W, H);

        // Card container
        ctx.fillStyle = 'rgba(255,255,255,0.05)';
        ctx.strokeStyle = 'rgba(255,255,255,0.12)';
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.roundRect(64, 64, W - 128, H - 128, 36);
        ctx.fill();
        ctx.stroke();

        // Pick selected lines or active + next 2 lines
        const p = lyricsState.payload;
        let pickIndices = Array.from(selectedShareIndices).sort((a, b) => a - b);
        if (!pickIndices.length && p?.lines?.length) {
            const start = Math.max(0, activeLineIdx);
            for (let i = start; i < Math.min(p.lines.length, start + 3); i++) pickIndices.push(i);
        }
        const quoteLines = pickIndices.map((i) => p?.lines?.[i]?.text).filter(Boolean);
        if (!quoteLines.length) quoteLines.push(currentTrack.title || 'RustMySpotify');

        // Header cover + track info
        let artDrawn = false;
        if (currentTrack.artUrl) {
            try {
                const img = new Image();
                img.crossOrigin = 'anonymous';
                await new Promise((res, rej) => { img.onload = res; img.onerror = rej; img.src = currentTrack.artUrl; });
                ctx.save();
                ctx.beginPath();
                ctx.roundRect(116, 116, 128, 128, 20);
                ctx.clip();
                ctx.drawImage(img, 116, 116, 128, 128);
                ctx.restore();
                artDrawn = true;
            } catch (_) {}
        }
        const tx = artDrawn ? 272 : 116;
        ctx.fillStyle = '#f4f4f6';
        ctx.font = '700 38px -apple-system, Segoe UI, sans-serif';
        ctx.fillText((currentTrack.title || 'Unknown Track').slice(0, 32), tx, 172);
        ctx.fillStyle = '#a0a6b2';
        ctx.font = '500 28px -apple-system, Segoe UI, sans-serif';
        ctx.fillText((currentTrack.artist || '').slice(0, 42), tx, 218);

        // Wrapped lyric quote text
        ctx.fillStyle = '#ffffff';
        ctx.font = '700 50px -apple-system, Segoe UI, sans-serif';
        let y = 370;
        for (const ql of quoteLines) {
            const words = ql.split(' ');
            let cur = '';
            for (const w of words) {
                const test = cur ? `${cur} ${w}` : w;
                if (ctx.measureText(test).width > W - 236) {
                    ctx.fillText(cur, 116, y);
                    y += 66;
                    cur = w;
                } else cur = test;
            }
            if (cur) { ctx.fillText(cur, 116, y); y += 84; }
            if (y > 880) break;
        }

        ctx.fillStyle = '#1ed760';
        ctx.font = '700 24px -apple-system, Segoe UI, sans-serif';
        ctx.fillText('RUSTMYSPOTIFY', 116, 948);
    };

    lyrShadow.getElementById('lyr-close').addEventListener('click', closeLyricsDrawer);
    lyrShadow.getElementById('lyr-back').addEventListener('click', (e) => { if (e.target.id === 'lyr-back') closeLyricsDrawer(); });
    lyrShadow.getElementById('lyr-rom').addEventListener('click', () => window.ipc?.postMessage('romanize:toggle'));
    lyrShadow.getElementById('lyr-minus').addEventListener('click', () => window.ipc?.postMessage('lyrics:offset:-250'));
    lyrShadow.getElementById('lyr-plus').addEventListener('click', () => window.ipc?.postMessage('lyrics:offset:250'));
    lyrShadow.getElementById('lyr-refresh').addEventListener('click', () => { lyricsState.loading = true; renderLyricsView(); window.ipc?.postMessage('lyrics:refresh'); });
    lyrShadow.getElementById('lyr-share').addEventListener('click', () => { shareBox.classList.add('open'); drawLyricShareCard(); });
    lyrShadow.getElementById('share-close').addEventListener('click', () => shareBox.classList.remove('open'));
    lyrShadow.getElementById('share-dl').addEventListener('click', () => {
        const url = shareCanvas.toDataURL('image/png');
        const a = document.createElement('a');
        a.href = url;
        a.download = `${(currentTrack.title || 'lyrics').replace(/[^a-z0-9-_]+/gi, '_')}_card.png`;
        a.click();
    });
    lyrShadow.getElementById('share-copy').addEventListener('click', () => {
        shareCanvas.toBlob(async (blob) => {
            if (!blob) return;
            try {
                await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
                window.__rmsShowToast?.('Lyric Share Card copied to clipboard');
            } catch (_) {
                window.__rmsShowToast?.('Clipboard blocked — use Download PNG');
            }
        });
    });

    // --- 3. Listening Stats, Heatmap, Wrapped PNG & Snooze Manager ---
    const statsHost = document.createElement('div');
    statsHost.id = 'rms-stats-host';
    statsHost.style.cssText = 'position:fixed;inset:0;z-index:2147483647;display:none;';
    const statsShadow = statsHost.attachShadow({ mode: 'open' });
    statsShadow.innerHTML = `
        <style>${SHARED_SHADOW_CSS}
            .backdrop { position: fixed; inset: 0; height: 100dvh; background: rgb(5 6 9 / 0.78); backdrop-filter: blur(10px); display: grid; place-items: center; padding: 18px; }
            .card { width: min(780px, 100%); max-height: 86dvh; overflow-y: auto; border-radius: 20px; padding: 20px; background: var(--bg1); border: 1px solid var(--border); box-shadow: 0 28px 72px rgb(0 0 0 / 0.8); color: var(--text); display: flex; flex-direction: column; gap: 14px; }
            .head { display: flex; justify-content: space-between; align-items: center; gap: 10px; }
            .tabs { display: flex; gap: 6px; flex-wrap: wrap; }
            .tab { border: 1px solid var(--border); border-radius: 999px; background: transparent; padding: 6px 13px; font-size: 12px; font-weight: 600; color: var(--muted); }
            .tab.active { background: var(--accent); color: oklch(0.14 0.01 250); border-color: transparent; }
            .kpis { display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 10px; }
            .kpi { padding: 12px; border-radius: 12px; background: var(--bg0); border: 1px solid rgb(255 255 255 / 0.08); }
            .kpi .val { font-size: 24px; font-weight: 800; color: var(--accent); font-variant-numeric: tabular-nums; }
            .kpi .lbl { font-size: 11px; color: var(--muted); margin-top: 2px; }
            .cols { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
            @media (max-width: 640px) { .cols { grid-template-columns: 1fr; } }
            .panel { padding: 12px; border-radius: 12px; background: var(--bg0); border: 1px solid rgb(255 255 255 / 0.08); display: flex; flex-direction: column; gap: 8px; }
            .panel h3 { font-size: 12px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--accent); margin: 0; }
            .rank-row { display: flex; justify-content: space-between; gap: 8px; font-size: 12.5px; }
            .heat-grid { display: grid; grid-template-columns: 32px repeat(24, minmax(0, 1fr)); gap: 3px; align-items: center; }
            .heat-cell { height: 14px; border-radius: 3px; background: rgb(255 255 255 / 0.05); }
            .heat-lbl { font-size: 10px; color: var(--muted); }
        </style>
        <div class="backdrop" id="st-back">
            <div class="card" role="dialog" aria-label="Listening Stats and Year Review">
                <div class="head">
                    <div><strong style="font-size:17px">Listening Stats &amp; Year Review</strong><div style="font-size:12px;color:var(--muted)">Privacy-first local stats (≥30s streams, excludes Private Session)</div></div>
                    <button type="button" class="tab" id="st-close">✕</button>
                </div>
                <div class="tabs">
                    <button type="button" class="tab active" data-tab="year">Year Review</button>
                    <button type="button" class="tab" data-tab="all">Heatmap &amp; All-Time</button>
                    <button type="button" class="tab" data-tab="snoozes">30-Day Snoozes</button>
                </div>
                <div id="st-body"></div>
                <canvas id="wrapped-canvas" width="1080" height="1350" style="display:none"></canvas>
            </div>
        </div>`;

    let activeStatsTab = 'year';
    const closeStatsOverlay = () => {
        if (!statsOpen) return false;
        statsOpen = false;
        statsHost.style.display = 'none';
        return true;
    };

    window.__rmsOpenStats = (tab) => {
        closeCommandPalette();
        closeLyricsDrawer();
        activeStatsTab = tab || 'year';
        statsOpen = true;
        statsHost.style.display = 'block';
        window.ipc?.postMessage('stats:request');
        renderStatsView();
    };

    const renderStatsView = () => {
        statsShadow.querySelectorAll('.tab[data-tab]').forEach((b) => b.classList.toggle('active', b.dataset.tab === activeStatsTab));
        const body = statsShadow.getElementById('st-body');
        body.textContent = '';

        if (activeStatsTab === 'snoozes') {
            const list = t2.filters.snoozeList || [];
            const box = document.createElement('div');
            box.className = 'panel';
            const h = document.createElement('h3');
            h.textContent = `Active 30-Day Snoozes (${list.length})`;
            box.appendChild(h);
            if (!list.length) {
                const p = document.createElement('div');
                p.style.cssText = 'font-size:12.5px;color:var(--muted);';
                p.textContent = 'No tracks or artists are snoozed. Open Ctrl+K to snooze the current track or artist for 30 days.';
                box.appendChild(p);
            } else {
                list.forEach((entry) => {
                    const row = document.createElement('div');
                    row.className = 'rank-row';
                    row.style.alignItems = 'center';
                    const lbl = document.createElement('span');
                    lbl.textContent = `[${entry.kind}] ${entry.label || entry.id} (${entry.daysLeft}d left)`;
                    const btn = document.createElement('button');
                    btn.type = 'button';
                    btn.className = 'tab';
                    btn.textContent = 'Unsnooze';
                    btn.addEventListener('click', () => window.ipc?.postMessage(`snooze:remove:${entry.kind}\t${entry.id}`));
                    row.appendChild(lbl);
                    row.appendChild(btn);
                    box.appendChild(row);
                });
            }
            body.appendChild(box);
            return;
        }

        const s = statsData;
        if (!s) {
            const p = document.createElement('div');
            p.style.cssText = 'font-size:13px;color:var(--muted);padding:16px;';
            p.textContent = 'Loading local listening history...';
            body.appendChild(p);
            return;
        }

        const isYear = activeStatsTab === 'year';
        const kpis = document.createElement('div');
        kpis.className = 'kpis';
        const cards = isYear
            ? [
                [String(s.yearStreams), `${s.year} Streams`],
                [String(s.yearMinutes), `${s.year} Minutes`],
                [String(s.longestStreakDays), 'Day Streak'],
                [String(s.activeDays), 'Active Days'],
            ]
            : [
                [String(s.totalStreams), 'Total Streams'],
                [String(s.totalMinutes), 'Total Minutes'],
                [String(s.uniqueTracks), 'Unique Tracks'],
                [String(s.uniqueArtists), 'Unique Artists'],
            ];
        cards.forEach(([v, l]) => {
            const c = document.createElement('div');
            c.className = 'kpi';
            const vd = document.createElement('div'); vd.className = 'val'; vd.textContent = v;
            const ld = document.createElement('div'); ld.className = 'lbl'; ld.textContent = l;
            c.appendChild(vd); c.appendChild(ld); kpis.appendChild(c);
        });
        body.appendChild(kpis);

        const cols = document.createElement('div');
        cols.className = 'cols';
        const mkListPanel = (title, items) => {
            const p = document.createElement('div'); p.className = 'panel';
            const h = document.createElement('h3'); h.textContent = title; p.appendChild(h);
            if (!items.length) {
                const em = document.createElement('div'); em.style.cssText = 'font-size:12px;color:var(--muted)'; em.textContent = 'Listen >=30s to populate.'; p.appendChild(em);
            } else {
                items.slice(0, 6).forEach((it, i) => {
                    const r = document.createElement('div'); r.className = 'rank-row';
                    const left = document.createElement('span');
                    left.textContent = `${i + 1}. ${it.name}${it.subtitle ? ' — ' + it.subtitle : ''}`;
                    const right = document.createElement('span');
                    right.style.color = 'var(--muted)';
                    right.textContent = `${it.plays}× • ${it.minutes}m`;
                    r.appendChild(left); r.appendChild(right); p.appendChild(r);
                });
            }
            return p;
        };
        cols.appendChild(mkListPanel(isYear ? `${s.year} Top Artists` : 'All-Time Top Artists', isYear ? s.yearTopArtists : s.topArtists));
        cols.appendChild(mkListPanel(isYear ? `${s.year} Top Tracks` : 'All-Time Top Tracks', isYear ? s.yearTopTracks : s.topTracks));
        body.appendChild(cols);

        if (isYear) {
            const btnRow = document.createElement('div');
            btnRow.style.cssText = 'display:flex;justify-content:flex-end;margin-top:8px;';
            const exp = document.createElement('button');
            exp.type = 'button';
            exp.className = 'tab active';
            exp.textContent = 'Download Wrapped Card (1080×1350 PNG)';
            exp.addEventListener('click', () => exportWrappedPng(s));
            btnRow.appendChild(exp);
            body.appendChild(btnRow);
        } else {
            const hp = document.createElement('div'); hp.className = 'panel';
            const hh = document.createElement('h3'); hh.textContent = '24 × 7 Listening Heatmap (Minutes by Hour)'; hp.appendChild(hh);
            const grid = document.createElement('div'); grid.className = 'heat-grid';
            const maxVal = Math.max(1, ...(s.heatmap || [0]));
            const days = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
            days.forEach((d, di) => {
                const lbl = document.createElement('div'); lbl.className = 'heat-lbl'; lbl.textContent = d; grid.appendChild(lbl);
                for (let h = 0; h < 24; h++) {
                    const val = s.heatmap?.[di * 24 + h] || 0;
                    const cell = document.createElement('div');
                    cell.className = 'heat-cell';
                    cell.title = `${d} ${String(h).padStart(2, '0')}:00 — ${val} min`;
                    if (val > 0) {
                        const alpha = (0.22 + 0.78 * (val / maxVal)).toFixed(2);
                        cell.style.background = `oklch(0.78 0.20 148 / ${alpha})`;
                    }
                    grid.appendChild(cell);
                }
            });
            hp.appendChild(grid);
            body.appendChild(hp);
        }
    };

    const exportWrappedPng = (s) => {
        const canvas = statsShadow.getElementById('wrapped-canvas');
        const ctx = canvas.getContext('2d');
        const W = 1080, H = 1350;
        const grad = ctx.createLinearGradient(0, 0, W, H);
        grad.addColorStop(0, '#0c1610');
        grad.addColorStop(0.5, '#131621');
        grad.addColorStop(1, '#090a0d');
        ctx.fillStyle = grad;
        ctx.fillRect(0, 0, W, H);

        ctx.fillStyle = '#1ed760';
        ctx.font = '800 30px -apple-system, Segoe UI, sans-serif';
        ctx.fillText(`RUSTMYSPOTIFY • ${s.year} YEAR REVIEW`, 72, 106);

        ctx.fillStyle = '#ffffff';
        ctx.font = '800 92px -apple-system, Segoe UI, sans-serif';
        ctx.fillText(`${s.yearMinutes.toLocaleString()} min`, 72, 232);
        ctx.fillStyle = '#a0a6b2';
        ctx.font = '600 34px -apple-system, Segoe UI, sans-serif';
        ctx.fillText(`${s.yearStreams} streams • ${s.longestStreakDays}-day longest streak`, 72, 290);

        const drawRank = (title, items, y0) => {
            ctx.fillStyle = '#1ed760';
            ctx.font = '700 26px -apple-system, Segoe UI, sans-serif';
            ctx.fillText(title, 72, y0);
            items.slice(0, 5).forEach((it, idx) => {
                ctx.fillStyle = '#f4f4f6';
                ctx.font = '700 34px -apple-system, Segoe UI, sans-serif';
                ctx.fillText(`${idx + 1}. ${it.name}`.slice(0, 34), 72, y0 + 54 + idx * 54);
            });
        };
        drawRank('TOP ARTISTS', s.yearTopArtists || [], 420);
        drawRank('TOP TRACKS', s.yearTopTracks || [], 820);

        const a = document.createElement('a');
        a.href = canvas.toDataURL('image/png');
        a.download = `rustmyspotify-wrapped-${s.year}.png`;
        a.click();
    };

    statsShadow.getElementById('st-close').addEventListener('click', closeStatsOverlay);
    statsShadow.getElementById('st-back').addEventListener('click', (e) => { if (e.target.id === 'st-back') closeStatsOverlay(); });
    statsShadow.querySelectorAll('.tab[data-tab]').forEach((b) => {
        b.addEventListener('click', () => { activeStatsTab = b.dataset.tab; renderStatsView(); });
    });

    // --- 4. Live Hotkey Customizer inside #rms-kbd-host ---
    const mountHotkeyCustomizer = () => {
        const kHost = document.getElementById('rms-kbd-host');
        const card = kHost?.shadowRoot?.querySelector('.card');
        if (!card) return;
        let sec = kHost.shadowRoot.getElementById('rms-custom-hk');
        if (!sec) {
            sec = document.createElement('div');
            sec.id = 'rms-custom-hk';
            sec.style.cssText = 'margin-top:8px;padding:12px;border-radius:12px;background:rgb(255 255 255 / 0.04);border:1px solid rgb(255 255 255 / 0.09);display:flex;flex-direction:column;gap:8px;';
            card.appendChild(sec);
        }
        sec.textContent = '';
        const hdr = document.createElement('div');
        hdr.style.cssText = 'display:flex;justify-content:space-between;align-items:center;';
        const title = document.createElement('div');
        title.style.cssText = 'font-size:11px;font-weight:700;text-transform:uppercase;letter-spacing:0.06em;color:#1ed760;';
        title.textContent = 'Custom & Global Hotkeys (Click to record)';
        const rst = document.createElement('button');
        rst.type = 'button';
        rst.textContent = 'Reset Defaults';
        rst.style.cssText = 'border:1px solid rgb(255 255 255 / 0.14);border-radius:999px;background:transparent;color:#d4d4d8;font-size:11px;padding:3px 9px;cursor:pointer;';
        rst.addEventListener('click', () => window.ipc?.postMessage('hotkey:reset'));
        hdr.appendChild(title); hdr.appendChild(rst); sec.appendChild(hdr);

        (t2.hotkeys || []).forEach((hk) => {
            const row = document.createElement('div');
            row.className = 'row';
            const lbl = document.createElement('span'); lbl.textContent = hk.label;
            const btns = document.createElement('span'); btns.className = 'keys';
            ['local', 'global'].forEach((scope) => {
                const b = document.createElement('button');
                b.type = 'button';
                b.style.cssText = 'border:1px solid rgb(255 255 255 / 0.15);border-radius:6px;background:rgb(255 255 255 / 0.08);color:#fff;font:600 11px ui-monospace,Consolas,monospace;padding:2px 7px;cursor:pointer;';
                const val = hk[scope];
                b.textContent = val ? `${scope === 'global' ? 'G:' : ''}${val}` : `${scope === 'global' ? 'Global: None' : 'Local: None'}`;
                b.addEventListener('click', () => {
                    if (recordingTarget) recordingTarget.btn.style.outline = '';
                    recordingTarget = { scope, id: hk.id, btn: b };
                    b.textContent = 'Press keys...';
                    b.style.outline = '2px solid #1ed760';
                });
                btns.appendChild(b);
            });
            row.appendChild(lbl); row.appendChild(btns); sec.appendChild(row);
        });
    };

    const eventToCombo = (e) => {
        if (['Control', 'Shift', 'Alt', 'Meta'].includes(e.key)) return null;
        const parts = [];
        if (e.ctrlKey) parts.push('Ctrl');
        if (e.altKey) parts.push('Alt');
        if (e.shiftKey) parts.push('Shift');
        if (e.metaKey) parts.push('Win');
        let k = e.key;
        if (k === ' ') k = 'Space';
        else if (k === '+') k = 'Equal';
        else if (k === '-') k = 'Minus';
        else if (k.startsWith('Arrow')) k = k.slice(5);
        else if (k.length === 1) k = k.toUpperCase();
        parts.push(k);
        return parts.join('+');
    };

    window.__rmsRecordingHotkey = (e) => {
        if (!recordingTarget) return false;
        e.preventDefault();
        e.stopPropagation();
        if (e.key === 'Escape') {
            recordingTarget = null;
            mountHotkeyCustomizer();
            return true;
        }
        if (e.key === 'Backspace' && !e.ctrlKey && !e.altKey) {
            const tgt = recordingTarget;
            recordingTarget = null;
            window.ipc?.postMessage(`hotkey_set:${tgt.scope}\t${tgt.id}\t`);
            return true;
        }
        const combo = eventToCombo(e);
        if (!combo) return true;
        const tgt = recordingTarget;
        recordingTarget = null;
        window.ipc?.postMessage(`hotkey_set:${tgt.scope}\t${tgt.id}\t${combo}`);
        return true;
    };

    window.__rmsRunAction = (actionId) => {
        switch (actionId) {
            case 'play_pause': window.__rmsPlayPause?.(); break;
            case 'next_track': window.__rmsNextTrack?.(); break;
            case 'prev_track': window.__rmsPrevTrack?.(); break;
            case 'mute_toggle': window.ipc?.postMessage('mute:toggle'); break;
            case 'volume_up': window.ipc?.postMessage('volume_delta:5'); break;
            case 'volume_down': window.ipc?.postMessage('volume_delta:-5'); break;
            case 'toggle_mini': window.ipc?.postMessage('mini:toggle'); break;
            case 'toggle_lyrics': window.__rmsToggleLyricsDrawer?.(); break;
            case 'toggle_private': window.ipc?.postMessage('private:toggle'); break;
            case 'command_palette': window.__rmsOpenCommandPalette?.(); break;
        }
    };

    window.__rmsHandleCustomHotkey = (e, editable) => {
        if (paletteOpen || lyricsOpen || statsOpen || editable) return false;
        const combo = eventToCombo(e);
        if (!combo) return false;
        for (const hk of (t2.hotkeys || [])) {
            if (hk.local && hk.local === combo && hk.local !== hk.defaultLocal) {
                e.preventDefault();
                e.stopPropagation();
                window.__rmsRunAction(hk.id);
                return true;
            }
        }
        return false;
    };

    window.__rmsCloseTier2Overlays = () => closeCommandPalette() || closeLyricsDrawer() || closeStatsOverlay();

    // --- Backend Sync Entrypoints ---
    window.__rmsTier2Sync = (next) => {
        Object.assign(t2, next || {});
        if (next?.filters) {
            t2.aiSet = new Set(next.filters.aiArtists || []);
            t2.snoozeArtistSet = new Set(next.filters.snoozedArtists || []);
            t2.snoozeTrackSet = new Set(next.filters.snoozedTracks || []);
        }
        window.__rmsUpdatePrivPopLabel?.(t2.privateSession, t2.privateMins || 0);
        mountHotkeyCustomizer();
        applyDomContentFilters();
        if (paletteOpen) renderPaletteList();
        if (lyricsOpen) renderLyricsView();
        if (statsOpen) renderStatsView();
    };

    window.__rmsLyricsData = (data) => {
        if (!data) return;
        lyricsState.loading = Boolean(data.loading);
        if (data.payload !== undefined) {
            lyricsState.payload = data.payload;
        }
        if (lyricsOpen) renderLyricsView();
    };

    window.__rmsStatsData = (data) => {
        statsData = data;
        if (statsOpen) renderStatsView();
    };

    const mountHosts = () => {
        const root = document.documentElement || document.body;
        if (!root) return;
        if (!document.getElementById('rms-cmd-host')) root.appendChild(cmdHost);
        if (!document.getElementById('rms-lyrics-host')) root.appendChild(lyrHost);
        if (!document.getElementById('rms-stats-host')) root.appendChild(statsHost);
        mountHotkeyCustomizer();
    };

    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mountHosts, { once: true });
    else mountHosts();
    setTimeout(mountHosts, 600);
})();
