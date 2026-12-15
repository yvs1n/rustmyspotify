(() => {
  const REPO = 'yvs1n/rustmyspotify';
  const RELEASES_API = `https://api.github.com/repos/${REPO}/releases/latest`;
  const DL_BASE = `https://github.com/${REPO}/releases/latest/download`;

  const ZONE_COPY = {
    titlebar: {
      tag: '01 / Custom Titlebar',
      note: 'A 38px top strip holds window buttons, shield count, volume percentage, and the download trigger so the player stays unobstructed underneath.'
    },
    adblock: {
      tag: '02 / Brave Adblock',
      note: 'Compiled Rust filter rules drop ad hosts and tracking calls at the WebView request hook before responses buffer.'
    },
    mixer: {
      tag: '03 / Per-App Audio',
      note: 'Drives WASAPI ISimpleAudioVolume directly on Windows, and page media gain on macOS and Linux, remembered across launches.'
    },
    spotdl: {
      tag: '04 / spotdl CLI',
      note: 'Grabs the open track, album, or playlist URL, asks where you want to save files, and spawns spotdl inside a terminal.'
    }
  };

  const PLATFORMS = {
    windows: {
      title: 'Windows 10 / 11 (x64)',
      subtitle: 'Microsoft Edge WebView2 runtime • SHA256 verified',
      primaryText: 'Download Zip',
      primaryHref: `${DL_BASE}/RustMySpotify-win64.zip`,
      altText: 'Direct .exe',
      altHref: `${DL_BASE}/rustmyspotify.exe`,
      cmd: 'scoop bucket add rustmyspotify https://github.com/yvs1n/rustmyspotify && scoop install rustmyspotify',
      assetFile: 'RustMySpotify-win64.zip',
      runtime: 'WebView2 (system)',
      keys: ['RustMySpotify-win64.zip', 'rustmyspotify.exe']
    },
    'macos-arm64': {
      title: 'macOS Apple Silicon (ARM64)',
      subtitle: 'Apple WKWebView runtime • Mach-O app bundle',
      primaryText: 'Download ARM64',
      primaryHref: `${DL_BASE}/RustMySpotify-macos-arm64.tar.gz`,
      altText: 'All Assets',
      altHref: `https://github.com/${REPO}/releases/latest`,
      cmd: 'tar -xzf RustMySpotify-macos-arm64.tar.gz && xattr -cr RustMySpotify.app && open RustMySpotify.app',
      assetFile: 'RustMySpotify-macos-arm64.tar.gz',
      runtime: 'WKWebView (system)',
      keys: ['RustMySpotify-macos-arm64.tar.gz']
    },
    'macos-x64': {
      title: 'macOS Intel (x86_64)',
      subtitle: 'Apple WKWebView runtime • Mach-O x64 bundle',
      primaryText: 'Download Intel',
      primaryHref: `${DL_BASE}/RustMySpotify-macos-x64.tar.gz`,
      altText: 'All Assets',
      altHref: `https://github.com/${REPO}/releases/latest`,
      cmd: 'tar -xzf RustMySpotify-macos-x64.tar.gz && xattr -cr RustMySpotify.app && open RustMySpotify.app',
      assetFile: 'RustMySpotify-macos-x64.tar.gz',
      runtime: 'WKWebView (system)',
      keys: ['RustMySpotify-macos-x64.tar.gz']
    },
    'linux-x64': {
      title: 'Linux Desktop (x86_64)',
      subtitle: 'GTK3 + WebKitGTK 4.1 runtime • ELF binary',
      primaryText: 'Download Tarball',
      primaryHref: `${DL_BASE}/RustMySpotify-linux-x64.tar.gz`,
      altText: 'All Assets',
      altHref: `https://github.com/${REPO}/releases/latest`,
      cmd: 'tar -xzf RustMySpotify-linux-x64.tar.gz && ./rustmyspotify',
      assetFile: 'RustMySpotify-linux-x64.tar.gz',
      runtime: 'WebKitGTK 4.1 (system)',
      keys: ['RustMySpotify-linux-x64.tar.gz']
    }
  };

  let activeOs = detectOs();
  let latestTag = 'v0.3.5';
  let liveUrls = {};

  function detectOs() {
    const ua = navigator.userAgent.toLowerCase();
    const p = (navigator.platform || '').toLowerCase();
    if (ua.includes('windows') || p.startsWith('win')) return 'windows';
    if (ua.includes('mac') || p.startsWith('mac')) {
      return ua.includes('arm') || ua.includes('apple') ? 'macos-arm64' : 'macos-x64';
    }
    if (ua.includes('linux')) return 'linux-x64';
    return 'windows';
  }

  function renderPlatform(osKey) {
    activeOs = osKey in PLATFORMS ? osKey : 'windows';
    const data = PLATFORMS[activeOs];

    document.querySelectorAll('.os-option').forEach((btn) => {
      btn.setAttribute('aria-selected', String(btn.dataset.os === activeOs));
    });

    const primaryUrl = liveUrls[data.keys[0]] || data.primaryHref;
    const altUrl = (data.keys[1] && liveUrls[data.keys[1]]) || data.altHref;

    document.getElementById('releaseOsTitle').textContent = data.title;
    document.getElementById('releaseOsSubtitle').textContent = data.subtitle;
    document.getElementById('releasePrimaryText').textContent = data.primaryText;
    document.getElementById('releasePrimaryHref').href = primaryUrl;
    document.getElementById('releaseAltText').textContent = data.altText;
    document.getElementById('releaseAltHref').href = altUrl;
    document.getElementById('releaseVerifyCmd').textContent = data.cmd;
    document.getElementById('releaseAssetFile').textContent = data.assetFile;
    document.getElementById('releaseRuntimeName').textContent = data.runtime;
    document.getElementById('releaseChecksumsLink').textContent = `${latestTag} • SHA256SUMS.txt`;

    const heroBtn = document.getElementById('heroPrimaryBtn');
    const heroLabel = document.getElementById('heroPrimaryLabel');
    const targetLine = document.getElementById('detectedTargetLine');
    if (heroBtn && heroLabel) {
      heroBtn.href = primaryUrl;
      heroLabel.textContent = `${data.primaryText} (${latestTag})`;
    }
    if (targetLine) {
      targetLine.textContent = `Target: ${data.title} • ${data.runtime}`;
    }
  }

  async function syncReleaseApi() {
    try {
      const res = await fetch(RELEASES_API, { headers: { Accept: 'application/vnd.github+json' } });
      if (!res.ok) return;
      const json = await res.json();
      if (json.tag_name) {
        latestTag = json.tag_name;
        document.querySelectorAll('[data-latest-version]').forEach((el) => {
          el.textContent = latestTag;
        });
      }
      if (Array.isArray(json.assets)) {
        const map = {};
        for (const a of json.assets) {
          if (a.name && a.browser_download_url) map[a.name] = a.browser_download_url;
        }
        liveUrls = map;
      }
      renderPlatform(activeOs);
    } catch {
      // Static fallback URLs remain active
    }
  }

  function setupInteractions() {
    // Scroll cleanly without mutating the browser URL with #hash
    const preferReduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    document.querySelectorAll('a[href^="#"]').forEach((anchor) => {
      anchor.addEventListener('click', (e) => {
        const href = anchor.getAttribute('href');
        if (!href || href === '#') return;
        const target = document.querySelector(href);
        if (!target) return;
        e.preventDefault();
        target.scrollIntoView({ behavior: preferReduced ? 'auto' : 'smooth', block: 'start' });
      });
    });

    const SIM_TRACKS = [
      { title: 'Oxidized Signal', artist: 'Analog Echo', context: 'Liked Songs' },
      { title: 'Sub-Zero Latency', artist: 'Native WebView Ensemble', context: 'Rusty Beats' },
      { title: 'Night Shift Compiler', artist: 'Modular Signals', context: 'Deep Focus Code' },
      { title: 'Copperline Keys', artist: 'Carbon & Tape', context: 'Night Drive Synth' }
    ];

    let trackIdx = 0;
    let isPlaying = !preferReduced;
    let shieldOn = true;
    let spotdlEnabled = true;
    let blockedCount = 14;
    let simVol = 82;
    let simMuted = false;

    const zoneTag = document.getElementById('zoneTag');
    const zoneNote = document.getElementById('zoneNote');
    const simTitlebar = document.querySelector('.rms-sim-titlebar');
    const simDownloadBtn = document.getElementById('simDownloadBtn');
    const simShieldBtn = document.getElementById('simShieldBtn');
    const simVolBox = document.querySelector('.rms-cap-vol');
    const simPopover = document.getElementById('simPopover');
    const simPopTitle = document.getElementById('simPopTitle');
    const simPopBody = document.getElementById('simPopBody');
    const simWindow = document.getElementById('simWindow');
    const simMinOverlay = document.getElementById('simMinimizedOverlay');

    const titleEl = document.getElementById('trackTitleDemo');
    const timerEl = document.getElementById('trackTimerDemo');
    const mixerRange = document.getElementById('mixerRangeInput');
    const mixerReadout = document.getElementById('mixerValueReadout');
    const simVolRange = document.getElementById('simVolumeRange');
    const simVolLabel = document.getElementById('simVolumeLabel');
    const simVolWrap = document.getElementById('simVolWrap');
    const simBarVolText = document.getElementById('simBarVolText');
    const simHomeView = document.getElementById('simHomeView');
    const applySimTheme = () => {
      if (simWindow) simWindow.dataset.simTheme = 'classic';
    };
    document.querySelectorAll('[data-sim-nav]').forEach((el) => {
      el.addEventListener('click', () => {
        document.querySelectorAll('[data-sim-nav]').forEach((x) => x.classList.toggle('is-on', x === el));
      });
    });
    document.getElementById('simSideBugBtn')?.addEventListener('click', () => showPopover('GitHub Bug Template', '<div>Opens GitHub Bug issue prefilled with OS, v0.3.5 info & optional screenshot.</div>'));
    document.getElementById('simSideFbBtn')?.addEventListener('click', () => showPopover('GitHub Feedback Template', '<div>Opens GitHub Feature Request template directly from the menu.</div>'));
    applySimTheme();
    const simPlayBtn = document.getElementById('simPlayBtn');
    const simScrub = document.getElementById('simScrubRange');
    const simElapsed = document.getElementById('simElapsed');

    const formatTime = (secs) => {
      const m = String(Math.floor(secs / 60)).padStart(2, '0');
      const s = String(secs % 60).padStart(2, '0');
      return `${m}:${s}`;
    };

    const syncVolume = (val, muted) => {
      simVol = Math.max(0, Math.min(100, Number(val)));
      simMuted = muted;
      const shown = simMuted ? 'Muted' : `${simVol}%`;
      if (simVolRange) simVolRange.value = String(simVol);
      if (simVolLabel) simVolLabel.textContent = shown;
      if (simVolWrap) simVolWrap.dataset.hover = simMuted ? 'Audio Muted' : `App Volume: ${simVol}%`;
      if (simBarVolText) simBarVolText.textContent = `Vol ${shown}`;
      if (mixerRange) mixerRange.value = String(simVol);
      if (mixerReadout) mixerReadout.textContent = shown;
    };

    const syncTrackUi = () => {
      const t = SIM_TRACKS[trackIdx];
      document.getElementById('simNpContext').textContent = t.context;
      document.getElementById('simNpBigTitle').textContent = t.title.toUpperCase();
      document.getElementById('simNpTrack').textContent = t.title;
      document.getElementById('simNpArtist').textContent = t.artist;
      document.getElementById('simBarTrack').textContent = t.title;
      document.getElementById('simBarArtist').textContent = t.artist;

      if (simPlayBtn) {
        simPlayBtn.innerHTML = isPlaying
          ? '<svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="6" y="4" width="4" height="16"></rect><rect x="14" y="4" width="4" height="16"></rect></svg>'
          : '<svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><polygon points="6 4 20 12 6 20 6 4"></polygon></svg>';
      }

      document.querySelectorAll('.rms-lib-btn').forEach((b) => {
        b.classList.toggle('is-selected', Number(b.dataset.trackIdx) === trackIdx);
      });
      document.querySelectorAll('.rms-quick-btn').forEach((b) => {
        b.classList.toggle('is-playing', Number(b.dataset.trackIdx) === trackIdx);
      });

      if (titleEl) titleEl.textContent = `${t.title} — ${t.artist}`;
      if (timerEl) {
        const cur = formatTime(Number(simScrub?.value || 102));
        timerEl.textContent = `${isPlaying ? 'PLAYING' : 'PAUSED'} • ${cur} / 03:18`;
      }
      syncListening();
    };

    const showPopover = (title, html) => {
      if (!simPopover || !simPopTitle || !simPopBody) return;
      simPopTitle.textContent = title;
      simPopBody.innerHTML = html;
      simPopover.classList.remove('is-hidden');
    };

    const clearSpotlights = () => {
      simTitlebar?.classList.remove('is-spotlight');
      simDownloadBtn?.classList.remove('is-spotlight');
      simShieldBtn?.classList.remove('is-spotlight');
      simVolBox?.classList.remove('is-spotlight');
    };

    const openDownloadPopover = () => {
      const slug = SIM_TRACKS[trackIdx].title.toLowerCase().replace(/\s+/g, '-');
      if (!spotdlEnabled) {
        showPopover(
          'spotdl Downloads Disabled',
          `<div>You declined spotdl setup, so the Download button stays grayed out cleanly.</div>
           <button type="button" class="btn btn-hairline" id="popEnableSpotdl">Re-enable spotdl Option</button>`
        );
        document.getElementById('popEnableSpotdl')?.addEventListener('click', () => {
          spotdlEnabled = true;
          simDownloadBtn?.classList.remove('disabled-dl');
          openDownloadPopover();
        });
        return;
      }

      showPopover(
        'spotdl CLI Launcher (Optional)',
        `<div>Runs <code>spotdl</code> in your terminal into a chosen folder, or decline if you only want the client.</div>
         <div class="rms-pop-cmd">&gt; spotdl "https://open.spotify.com/track/${slug}"</div>
         <div style="display:flex; gap:6px; flex-wrap:wrap;">
           <button type="button" class="btn btn-hairline" id="popDeclineSpotdl">Decline &amp; Gray Out</button>
         </div>`
      );
      document.getElementById('popDeclineSpotdl')?.addEventListener('click', () => {
        spotdlEnabled = false;
        simDownloadBtn?.classList.add('disabled-dl');
        openDownloadPopover();
      });
    };

    const openShieldPopover = () => {
      const nextStatus = shieldOn ? 'Pause Shield' : 'Enable Shield';
      showPopover(
        `Brave Adblock (${shieldOn ? 'Active' : 'Paused'})`,
        `<div>Blocked requests this session: <strong class="tabular">${blockedCount}</strong></div>
         <div class="rms-pop-cmd">adeventtracker.spotify.com • BLOCKED<br/>doubleclick.net/pagead • BLOCKED</div>
         <button type="button" class="btn btn-hairline" id="popToggleShield">${nextStatus}</button>`
      );
      document.getElementById('popToggleShield')?.addEventListener('click', () => {
        shieldOn = !shieldOn;
        simShieldBtn?.classList.toggle('is-on', shieldOn);
        simShieldBtn?.setAttribute('aria-pressed', String(shieldOn));
        if (simShieldBtn) {
          simShieldBtn.dataset.hover = shieldOn ? `Ad Shield On • ${blockedCount} blocked` : 'Ad Shield Paused';
        }
        const banner = document.getElementById('simAdStatusBanner');
        if (banner) banner.textContent = shieldOn ? 'Ad Shield: Active' : 'Ad Shield: Paused';
        openShieldPopover();
      });
    };

    // Hotspot chips spotlight & activate the matching interactive control
    document.querySelectorAll('.hotspot-chip').forEach((chip) => {
      chip.addEventListener('click', () => {
        const key = chip.dataset.zone;
        const info = ZONE_COPY[key];
        if (!info) return;
        document.querySelectorAll('.hotspot-chip').forEach((c) => c.setAttribute('aria-pressed', String(c === chip)));
        if (zoneTag) zoneTag.textContent = info.tag;
        if (zoneNote) zoneNote.textContent = info.note;

        clearSpotlights();
        simMinOverlay?.classList.add('is-hidden');
        if (key === 'titlebar') {
          simTitlebar?.classList.add('is-spotlight');
          simPopover?.classList.add('is-hidden');
        } else if (key === 'adblock') {
          simShieldBtn?.classList.add('is-spotlight');
          openShieldPopover();
        } else if (key === 'mixer') {
          simVolBox?.classList.add('is-spotlight');
          simPopover?.classList.add('is-hidden');
        } else if (key === 'spotdl') {
          simDownloadBtn?.classList.add('is-spotlight');
          openDownloadPopover();
        }
      });
    });

    simDownloadBtn?.addEventListener('click', openDownloadPopover);
    simShieldBtn?.addEventListener('click', openShieldPopover);

    document.getElementById('simAdBreakBtn')?.addEventListener('click', () => {
      const banner = document.getElementById('simAdStatusBanner');
      if (shieldOn) {
        blockedCount += 1;
        document.getElementById('simShieldCount').textContent = String(blockedCount);
        if (banner) banner.textContent = `Intercepted & skipped ad slot #${blockedCount}`;
      } else if (banner) {
        banner.textContent = 'Ad break playing (Shield is paused)';
      }
    });

    document.getElementById('simPopClose')?.addEventListener('click', () => {
      simPopover?.classList.add('is-hidden');
    });

    document.getElementById('simMuteBtn')?.addEventListener('click', () => {
      syncVolume(simVol, !simMuted);
    });

    simVolRange?.addEventListener('input', () => syncVolume(simVolRange.value, false));
    mixerRange?.addEventListener('input', () => syncVolume(mixerRange.value, false));

    document.getElementById('simMinBtn')?.addEventListener('click', () => {
      simPopover?.classList.add('is-hidden');
      simMinOverlay?.classList.remove('is-hidden');
    });
    document.getElementById('simRestoreBtn')?.addEventListener('click', () => {
      simMinOverlay?.classList.add('is-hidden');
    });
    document.getElementById('simMaxBtn')?.addEventListener('click', () => {
      simWindow?.classList.toggle('is-expanded');
    });
    document.getElementById('simResetBtn')?.addEventListener('click', () => {
      clearSpotlights();
      spotdlEnabled = true;
      simDownloadBtn?.classList.remove('disabled-dl');
      simPopover?.classList.add('is-hidden');
      simMinOverlay?.classList.add('is-hidden');
      simWindow?.classList.remove('is-expanded');
      syncVolume(82, false);
    });

    // Playlist / track picking & live search filter
    document.querySelectorAll('[data-track-idx]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const idx = Number(btn.dataset.trackIdx) % SIM_TRACKS.length;
        trackIdx = idx;
        isPlaying = true;
        syncTrackUi();
        if (btn.classList.contains('rms-lib-btn')) {
          showSimView('entity', idx);
        }
      });
    });

    const filterCards = () => {
      const q = (document.getElementById('simSearchInput')?.value || '').trim().toLowerCase();
      const activeCat = document.querySelector('.rms-sp-chip.is-selected')?.dataset.cat || 'all';
      document.querySelectorAll('#simQuickGrid .rms-quick-btn, #simMixGrid .rms-mix-tile').forEach((el) => {
        const catMatch = activeCat === 'all' || el.dataset.cat === activeCat;
        const textMatch = !q || el.textContent.toLowerCase().includes(q);
        el.classList.toggle('is-filtered-out', !(catMatch && textMatch));
      });
    };

    document.querySelectorAll('.rms-sp-chip').forEach((chip) => {
      chip.addEventListener('click', () => {
        document.querySelectorAll('.rms-sp-chip').forEach((c) => c.classList.toggle('is-selected', c === chip));
        filterCards();
      });
    });

    document.getElementById('simSearchInput')?.addEventListener('input', filterCards);
    document.getElementById('simHomeBtn')?.addEventListener('click', () => {
      const input = document.getElementById('simSearchInput');
      if (input) input.value = '';
      document.querySelector('.rms-sp-chip[data-cat="all"]')?.click();
    });

    // Transport sync (bottom bar + Section 02 taskbar bar)
    const togglePlay = () => {
      isPlaying = !isPlaying;
      syncTrackUi();
    };
    const nextTrack = () => {
      trackIdx = (trackIdx + 1) % SIM_TRACKS.length;
      isPlaying = true;
      syncTrackUi();
    };
    const prevTrack = () => {
      trackIdx = (trackIdx - 1 + SIM_TRACKS.length) % SIM_TRACKS.length;
      isPlaying = true;
      syncTrackUi();
    };

    simPlayBtn?.addEventListener('click', togglePlay);
    document.getElementById('simNextBtn')?.addEventListener('click', nextTrack);
    document.getElementById('simPrevBtn')?.addEventListener('click', prevTrack);
    document.getElementById('btnPlayDemo')?.addEventListener('click', togglePlay);
    document.getElementById('btnNextDemo')?.addEventListener('click', nextTrack);
    document.getElementById('btnPrevDemo')?.addEventListener('click', prevTrack);

    simScrub?.addEventListener('input', () => {
      if (simElapsed) simElapsed.textContent = formatTime(Number(simScrub.value));
      syncTrackUi();
    });

    // The main player, lyric preview and taskbar use the same timeline.
    const listen = document.getElementById('demoLyrics');
    const lyricButton = document.getElementById('tryLyrics');
    const verses = [...listen.querySelectorAll('button:not(.try-lyrics)')];
    const miniToggle = document.getElementById('miniToggle');
    const taskProgress = document.getElementById('taskProgress');
    const stanza = [
      'Streetlights soften in the rain', 'The signal travels down the line',
      'A little static in the air', 'Your voice comes through the wires',
      'The last train crosses the bay', 'We watch the water catch the light',
      'The city moves beneath our feet', 'And everything falls into time'
    ];
    let previousTrack = trackIdx;
    let elapsed = Number(simScrub.value), anchor = performance.now(), animation, visible = true;
    const showLyrics = enabled => {
      listen.hidden = !enabled;
      simWindow.classList.toggle('listening', enabled);
      lyricButton.setAttribute('aria-pressed',String(enabled));
      lyricButton.textContent = enabled ? 'Back to library' : 'Show lyrics';
      simMinOverlay.classList.add('is-hidden');
      if (enabled) {
        simPopover.classList.add('is-hidden');
        clearSpotlights();
      }
      document.getElementById('zoneCalloutBar').hidden = enabled;
      renderTime();
    };
    function renderTime() {
      cancelAnimationFrame(animation);
      const line = Math.min(32, Math.floor(elapsed / 6));
      const lyric = n => stanza[(n + trackIdx * 2) % stanza.length];
      const time = formatTime(Math.floor(elapsed));
      simElapsed.textContent = time;
      simScrub.value = Math.floor(elapsed);
      if (timerEl) timerEl.textContent = (isPlaying ? 'PLAYING' : 'PAUSED') + ' • ' + time + ' / 03:18';
      taskProgress.style.setProperty('--position', elapsed / 198 * 100 + '%');
      document.getElementById('taskTime').textContent = time + ' / 03:18';
      document.getElementById('miniLine').textContent = lyric(line);
      verses.forEach((btn,i) => {
        const index = line + i - 1;
        btn.disabled = index < 0 || index >= 33;
        const text = btn.disabled ? '' : lyric(index);
        if (btn.textContent !== text) btn.textContent = text;
        btn.onclick = () => {
          simScrub.value = index * 6;
          simScrub.dispatchEvent(new Event('input'));
        };
      });
      if (listen.hidden || !isPlaying || preferReduced || !visible || document.hidden || !simMinOverlay.classList.contains('is-hidden')) {
        verses[1].style.setProperty('--fill','100%');
        return;
      }
      const paint = () => {
        const fraction = (elapsed % 6 + (performance.now() - anchor) / 1000) / 6;
        verses[1].style.setProperty('--fill',Math.min(100,fraction * 100) + '%');
        animation = requestAnimationFrame(paint);
      };
      paint();
    }
    function syncListening() {
      if (trackIdx !== previousTrack) simScrub.value = 0;
      previousTrack = trackIdx;
      elapsed = Number(simScrub.value);
      anchor = performance.now();
      const track = SIM_TRACKS[trackIdx];
      document.getElementById('listenTitle').textContent = track.title;
      document.getElementById('listenArtist').textContent = track.artist;
      document.getElementById('miniSong').textContent = track.title + ' · ' + track.artist;
      miniToggle.textContent = isPlaying ? 'Pause' : 'Play';
      taskProgress.classList.toggle('paused',!isPlaying);
      renderTime();
    }
    lyricButton.onclick = () => showLyrics(listen.hidden);
    document.getElementById('listenMinimize').onclick = () => document.getElementById('simMinBtn').click();
    miniToggle.onclick = togglePlay;
    for (const id of ['simMinBtn','simRestoreBtn']) document.getElementById(id).addEventListener('click',renderTime);
    document.querySelectorAll('.hotspot-chip,#simResetBtn').forEach(btn => {
      btn.addEventListener('click', () => showLyrics(false));
    });
    const observer = new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; anchor = performance.now(); renderTime(); });
    observer.observe(simWindow);
    document.addEventListener('visibilitychange', () => { anchor = performance.now(); renderTime(); });
    setInterval(() => {
      if (!isPlaying || document.hidden || !visible) return;
      const now = performance.now();
      elapsed = (elapsed + (now - anchor) / 1000) % 198;
      anchor = now;
      renderTime();
    },1000);

    syncTrackUi();
    syncVolume(82, false);

    // GitHub Feedback / Feature Request Builder
    let fbKind = 'feature';
    const fbFeatureBtn = document.getElementById('fbTypeFeature');
    const fbBugBtn = document.getElementById('fbTypeBug');
    const fbTitle = document.getElementById('fbTitleInput');
    const fbBody = document.getElementById('fbBodyInput');
    const fbOpen = document.getElementById('fbOpenGithub');
    const fbCopy = document.getElementById('fbCopyTemplate');

    const buildFeedbackMarkdown = () => {
      const osText = PLATFORMS[activeOs]?.title || 'Desktop';
      const detail = (fbBody?.value || '').trim() || '_Describe what should happen here._';
      if (fbKind === 'bug') {
        return `### Environment\n- OS: ${osText}\n- Client Version: ${latestTag}\n\n### What happened?\n${detail}\n`;
      }
      return `### Proposed Feature / Feedback\n${detail}\n\n### Target OS\n- ${osText}\n`;
    };

    const syncFeedbackHref = () => {
      if (!fbOpen) return;
      const prefix = fbKind === 'bug' ? '[Bug]: ' : '[Feature]: ';
      const title = prefix + ((fbTitle?.value || '').trim() || 'Short summary');
      const template = fbKind === 'bug' ? 'bug_report.yml' : 'feature_request.yml';
      const params = new URLSearchParams({
        template,
        title,
        body: buildFeedbackMarkdown()
      });
      fbOpen.href = `https://github.com/${REPO}/issues/new?${params.toString()}`;
    };

    fbFeatureBtn?.addEventListener('click', () => {
      fbKind = 'feature';
      fbFeatureBtn.setAttribute('aria-pressed', 'true');
      fbBugBtn?.setAttribute('aria-pressed', 'false');
      syncFeedbackHref();
    });
    fbBugBtn?.addEventListener('click', () => {
      fbKind = 'bug';
      fbFeatureBtn?.setAttribute('aria-pressed', 'false');
      fbBugBtn.setAttribute('aria-pressed', 'true');
      syncFeedbackHref();
    });
    fbTitle?.addEventListener('input', syncFeedbackHref);
    fbBody?.addEventListener('input', syncFeedbackHref);
    syncFeedbackHref();

    fbCopy?.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(buildFeedbackMarkdown());
        fbCopy.textContent = 'Copied Markdown';
        setTimeout(() => {
          fbCopy.textContent = 'Copy Markdown';
        }, 1600);
      } catch {
        // Ignored
      }
    });

    // Copy Command with optical blur icon crossfade
    const copyBtn = document.getElementById('copyCmdBtn');
    const idleIcon = copyBtn?.querySelector('[data-copy-idle]');
    const doneIcon = copyBtn?.querySelector('[data-copy-done]');
    copyBtn?.addEventListener('click', async () => {
      const cmd = document.getElementById('releaseVerifyCmd')?.textContent || '';
      try {
        await navigator.clipboard.writeText(cmd);
        idleIcon?.classList.add('is-hidden');
        doneIcon?.classList.remove('is-hidden');
        setTimeout(() => {
          idleIcon?.classList.remove('is-hidden');
          doneIcon?.classList.add('is-hidden');
        }, 1600);
      } catch {
        // Clipboard permission ignored
      }
    });

    // Multi-View Interface Gallery Switcher
    const galleryMainImg = document.getElementById('galleryMainImg');
    const galleryTitle = document.getElementById('galleryCaptionTitle');
    const galleryNote = document.getElementById('galleryCaptionNote');
    const galleryBtns = document.querySelectorAll('.gallery-thumb');
    galleryBtns.forEach((btn) => {
      btn.addEventListener('click', () => {
        const src = btn.dataset.src;
        if (src && galleryMainImg) galleryMainImg.src = src;
        if (galleryTitle && btn.dataset.title) galleryTitle.textContent = btn.dataset.title;
        if (galleryNote && btn.dataset.note) galleryNote.textContent = btn.dataset.note;
        galleryBtns.forEach((b) => {
          const active = b === btn;
          b.classList.toggle('is-active', active);
          b.setAttribute('aria-selected', String(active));
        });
      });
    });
  }

  function renderChangelog() {
    const feed = document.getElementById('changelogFeed');
    const items = Array.isArray(window.RMS_CHANGELOG) ? window.RMS_CHANGELOG : [];
    if (!feed || !items.length) return;
    feed.innerHTML = items
      .map((rel) => {
        const entries = (rel.items || [])
          .map((it) => {
            const title = it.t ? `<strong>${it.t}:</strong> ` : '';
            return `<li>${title}${it.d}</li>`;
          })
          .join('');
        const date = rel.date ? `<span class="changelog-date tabular">${rel.date}</span>` : '';
        return `<article class="changelog-card">
          <div class="changelog-head">
            <code class="version-pill tabular">${rel.v}</code>
            ${date}
          </div>
          <ul class="changelog-list">${entries}</ul>
        </article>`;
      })
      .join('');
  }

  document.addEventListener('DOMContentLoaded', () => {
    document.querySelectorAll('.os-option').forEach((btn) => {
      btn.addEventListener('click', () => renderPlatform(btn.dataset.os));
    });
    renderPlatform(activeOs);
    renderChangelog();
    setupInteractions();
    syncReleaseApi();
  });
})();
