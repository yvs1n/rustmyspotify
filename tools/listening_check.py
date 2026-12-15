"""Offline playback UI regression checks. Requires Python Playwright and Edge.
Run python tools/listening_check.py from the checkout. No account or media needed.
"""
import os
from pathlib import Path
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "src/assets"
KEY = "A" * 22


def capture(page, name):
    if directory := os.environ.get("RMS_CAPTURES"):
        page.screenshot(path=str(Path(directory) / (name + ".png")))


def lyrics():
    phrases = ["As the daylight disappears", "We take the long way home",
               "The signal changes slowly", "Across the river we go",
               "Every light becomes a star", "The last train passes by"]
    lines = []
    for i, line in enumerate(phrases * 5):
        start = i * 5000
        words = [dict(text=text + " ", startMs=start+j*700, endMs=start+(j+1)*700)
                 for j, text in enumerate(line.split())]
        lines.append(dict(text=line, startMs=start, endMs=start+5000, words=words))
    return dict(trackKey=KEY, source="Sample", synced=True, wordSynced=True,
                offsetMs=0, lines=lines)


def player(page):
    page.set_content(f"""<!doctype html><body style="background:#111">
        <div data-testid="now-playing-widget">
        <a data-testid="context-item-link" href="/track/{KEY}">After Hours</a>
        <span data-testid="context-item-info-artist"><a href="/artist/{'B'*22}">River North</a></span>
        <img src="https://example.invalid/cover.svg"></div>
        <button id="origin" data-testid="control-button-playpause" aria-label="Play"></button>
        <div data-testid="playback-progressbar"><input id="slider" type="range" max="150000" value="31600"></div>
        <main></main></body>""")
    js = page.evaluate
    js("""css => {
        window.__RMS_CLEAN_CSS = css;
        window.__rmsSeparateBar = true;
        window.messages = [];
        window.ipc = {postMessage:m=>messages.push(m)};
        document.querySelector('main').innerHTML = Array.from({length:200},(_,i)=>
            '<div data-testid="tracklist-row"><a href="/track/'+'A'.repeat(22)+'">Song</a>'+
            '<a href="/artist/'+(i?'C':'B').repeat(22)+'">Artist</a></div>').join('');
        window.scans = window.samples = 0;
        const all = document.querySelectorAll.bind(document), one = document.querySelector.bind(document);
        document.querySelectorAll = s => {
            if (s.includes('tracklist-row') && s.includes('"card"')) scans++;
            return all(s);
        };
        document.querySelector = s => {
            if (s.includes('playback-progressbar')) samples++;
            return one(s);
        };
    }""", (ASSETS / "spotify_clean.css").read_text("utf8"))
    page.add_script_tag(content="\n".join((ASSETS/n).read_text("utf8") for n in
                                          ("player_theme.js", "spotify_bridge.js", "spotify_tier2.js")))
    js("""() => {
        window.root = document.getElementById('rms-lyrics-host').shadowRoot;
        window.row = () => root.querySelector('.active')?.dataset.idx;
        window.lines = root.getElementById('lyr-lines');
        __rmsTier2Sync({filters:{mode:'mark',aiArtists:['B'.repeat(22)]}});
    }""")
    page.focus("#origin")
    page.keyboard.press("y")
    assert js("root.activeElement?.id") == "lyr-expand"
    js("p=>__rmsLyricsData({payload:p})", lyrics())
    page.wait_for_timeout(1050)
    assert js("row()") == "6"
    assert js("document.querySelectorAll('.rms-ai-badge').length") == 1
    js("scans=samples=0")
    page.wait_for_timeout(1500)
    assert js("[scans,samples]") == [0, 0]
    fill = js("root.querySelectorAll('.active .word')[2].style.getPropertyValue('--fill')")
    assert 0 < float(fill.rstrip('%')) < 100
    js("messages.length=0; __rmsToggleProgress()")
    assert js("messages.includes('progress:none')")
    js("__rmsToggleProgress()")
    assert js("messages.includes('progress:211')")
    page.click("#lyr-expand")
    page.wait_for_timeout(350)
    capture(page, "expanded")
    page.set_viewport_size(dict(width=640, height=500))
    page.wait_for_timeout(250)
    capture(page, "compact")
    assert js("""[...root.querySelectorAll('.head, .transport, .album, .page')].every(el => {
        const r = el.getBoundingClientRect();
        return r.x >= 0 && r.right <= innerWidth && r.y >= 0 && r.bottom <= innerHeight;
    })""")
    page.set_viewport_size(dict(width=1280, height=760))
    page.click("#lyr-focus")
    page.wait_for_timeout(350)
    capture(page, "focus")
    js("messages.length=0;lines.children[18].click()")
    assert js("row()") == "18"
    assert js("messages.includes('progress:600') && messages.some(m=>m.startsWith('track:') && m.includes('\\t90000\\t'))")
    js("""slider.parentElement.dataset.testid='progress-bar';lines.children[15].click()""")
    assert js("slider.value") == "75000"
    assert js("row()") == "15"
    js("""lines.dispatchEvent(new WheelEvent('wheel'));lines.scrollTop=132;
        slider.value=80500;slider.dispatchEvent(new Event('input',{bubbles:true}))""")
    page.wait_for_timeout(300)
    assert js("lines.scrollTop") == 132
    page.click("#follow")
    page.wait_for_timeout(750)
    assert js("lines.scrollTop") > 132
    page.keyboard.press("Control+k")
    page.keyboard.type("lyrics")
    page.keyboard.press("Escape")
    assert js("root.host.style.display") == "block"
    page.keyboard.press("Tab")
    assert js("!!root.activeElement")
    js("""lines.children[6].dispatchEvent(new MouseEvent('click',{shiftKey:true}));
        document.querySelector('a').href='/track/'+'C'.repeat(22);
        document.querySelector('a').textContent='Second Track'""")
    page.wait_for_timeout(300)
    js("p=>__rmsLyricsData({payload:p})", lyrics())
    assert js("!root.querySelector('.line')")
    js("p=>__rmsLyricsData({payload:p})", dict(lyrics(),trackKey="C"*22))
    assert js("!root.querySelector('.sel')")
    page.emulate_media(reduced_motion="reduce")
    assert js("getComputedStyle(lines.children[0]).transitionDuration") == "0s"
    page.keyboard.press("Escape")
    assert js("document.activeElement.id") == "origin"
    js("""messages.length=0; slider.value=40000;
        document.getElementById('origin').setAttribute('aria-label','Pause')""")
    page.wait_for_function("messages.includes('state:playing')")
    js("slider.value=55500")
    page.wait_for_function("messages.includes('progress:370')")
    assert js("messages.some(m=>m.startsWith('track:') && m.includes('\\t55500\\t'))")
    print("PASS · timed fill, paused idle, seeking, scroll, focus, track reset and reduced motion")


def mini(page):
    for mode,w,h in [('strip',340,56),('wide',420,148),('square',220,260)]:
        page.set_viewport_size(dict(width=w,height=h))
        page.set_content((ASSETS / 'mini_player.html').read_text('utf8'))
        page.add_script_tag(path=str(ASSETS / 'player_theme.js'))
        page.evaluate("""mode => __rmsMiniSync({mode,title:'After Hours',artist:'River North',
            artUrl:'https://example.invalid/cover.svg',progress:400,playing:true,lyric:'The last train passes by'})""",mode)
        page.wait_for_timeout(250)
        assert page.evaluate("""['title','btn-prev','btn-play','btn-next'].every(id=>{
            const r=document.getElementById(id).getBoundingClientRect();
            return r.width && r.x>=0 && r.right<=innerWidth && r.top>=0 && r.bottom<=innerHeight;
        })""")
        capture(page,mode)
    print("PASS · all three mini layouts")


def website(page):
    page.goto((ROOT / "docs/index.html").as_uri())
    for w in (1280,390):
        page.set_viewport_size(dict(width=w,height=850))
        page.click("#tryLyrics")
        page.locator(".demo-lines button").nth(2).click()
        page.locator("#demoLyrics").scroll_into_view_if_needed()
        assert page.evaluate("""['.rms-sp-player','.rms-sim-titlebar'].every(selector=>{
            const el=document.querySelector(selector);
            return el.scrollWidth <= el.clientWidth+1 && el.scrollHeight <= el.clientHeight+1;
        })""")
        capture(page, "site-" + str(w))
        page.click("#listenMinimize")
        assert page.is_visible("#simMinimizedOverlay")
        assert page.evaluate("taskTime.textContent.startsWith(simElapsed.textContent)")
        page.click("#simRestoreBtn")
        assert page.is_visible("#demoLyrics")
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        page.click("#tryLyrics")
    print("PASS · website lyric seek, taskbar and restore")


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel=os.environ.get("RMS_BROWSER", "msedge"))
        context = browser.new_context(viewport=dict(width=1280,height=760))
        context.route("**/*", lambda route: route.continue_() if route.request.url.startswith("file:") else route.abort())
        context.route("https://example.invalid/cover.svg", lambda route: route.fulfill(
            headers={"Access-Control-Allow-Origin":"*"},content_type="image/svg+xml",body="""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 400">
            <defs><linearGradient id="sky" x2="0" y2="1"><stop stop-color="#a13c45"/><stop offset="1" stop-color="#ffb98a"/></linearGradient></defs>
            <path fill="url(#sky)" d="M0 0H400V400H0Z"/><circle cx="258" cy="172" r="100" fill="#ffdcaa"/>
            <path fill="#962948" d="M0 260Q165 280 400 155V400H0Z"/><path fill="#371831" d="M0 190Q130 190 400 340V400H0Z"/></svg>"""))
        errors = []
        for check in (player,mini,website):
            tab = context.new_page()
            tab.set_default_timeout(4000)
            tab.on("pageerror",lambda e:errors.append(str(e)))
            check(tab)
            tab.close()
        assert not errors, errors
        browser.close()
