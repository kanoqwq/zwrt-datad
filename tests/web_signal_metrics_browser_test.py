"""Real bundled UI with synthetic receive measurements; no modem or device writes."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit
import base64
import gzip
import json
import threading
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / 'web/dist'
OUT = ROOT / 'build/reports/signal-ui-preview'
OUT.mkdir(parents=True, exist_ok=True)
PREFIX = '/fixture/device'
TOKEN = 'f' * 48
ASSETS = {route: (DIST / file, mime) for route, file, mime in json.loads((DIST / 'asset-manifest.json').read_text())}
scheme = 'dark'
theme_style = 'standard'
state = {
    'datad': {'version': '99999'}, 'device': {'model_name': 'MU5120', 'market_name': 'U50 Pro'},
    'net': {'type': 'SA', 'operator': '中国联通', 'nr_band': 'n78', 'nr_pci': 393, 'nr_channel': 627264,
            'nr_bw': '100MHz', 'nr_rsrp': -99, 'nr_rsrq': -13, 'nr_snr': 5.5, 'nr_rssi': -92,
            'nr_cell_id': '123456789', 'nr_tac': '123456', 'wan_status': 'connected', 'nrca': ''},
    'sim': {'current_slot': 1, 'dual_sim': 1},
    'system': {'uptime': 183654, 'cpu_usage': 8, 'mem_used_pct': 35, 'cpu_temp': 31},
    'wlan': {'enabled': 1}, 'battery': {'percent': 53, 'charging': 2, 'bat_uv': 4000000, 'bat_ua': -450000},
    'traffic': {'today_rx_bytes': 43306188, 'today_tx_bytes': 102400, 'month_rx_bytes': 4294967296, 'month_tx_bytes': 0, 'rx_speed': 15000000, 'tx_speed': 1500000},
    'neighbor': {'cells': [{'rat': 'NR', 'pci': 395, 'arfcn': 627264, 'band': 78, 'rsrp_dbm': -110, 'sinr_db': -2}]},
}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_): pass
    def reply(self, data, status=200, mime='application/json'):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        self.send_response(status)
        self.send_header('Content-Type', mime)
        self.send_header('Content-Length', str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    def do_GET(self):
        path = urlsplit(self.path).path.removeprefix(PREFIX)
        if path.startswith('/ui/'):
            asset = ASSETS.get(path)
            return self.reply(gzip.decompress(asset[0].read_bytes()), mime=asset[1]) if asset else self.reply({}, 404)
        if path == '/ui-theme':
            return self.reply({'configured': True, 'colorScheme': scheme, 'accent': '#228be6', 'style': theme_style})
        if self.headers.get('Authorization') != 'Bearer ' + TOKEN: return self.reply({}, 401)
        if path == '/state': return self.reply(state)
        if path == '/capabilities': return self.reply({'controls': []})
        return self.reply({'ok': True, 'entries': [], 'clients': []})
    def do_POST(self):
        path = urlsplit(self.path).path.removeprefix(PREFIX)
        if path == '/auth/login':
            assert self.headers.get('Authorization') == 'Basic ' + base64.b64encode(b'admin:fixture-password').decode()
            return self.reply({'ok': True, 'access_token': TOKEN})
        raise AssertionError('This preview must not issue writes: ' + path)


server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()
try:
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        page = browser.new_page(viewport={'width': 1440, 'height': 1000}, device_scale_factor=1)
        page.set_default_timeout(12000)
        errors = []
        page.on('pageerror', lambda error: errors.append(str(error)))
        page.goto(f'http://127.0.0.1:{server.server_port}{PREFIX}/ui/')
        page.get_by_label('管理密码', exact=False).fill('fixture-password')
        page.get_by_role('button', name='登录设备', exact=True).click()
        page.locator('.overview-metrics').wait_for()
        expect(page.locator('.overview-metrics .radio-value[data-tone="fair"]')).to_have_count(2)
        expect(page.get_by_role('progressbar', name='设备剩余电量')).to_have_attribute('aria-valuenow', '53')
        expect(page.locator('.battery-watts')).to_have_text('· 1.8 W')
        page.locator('.overview-metrics').screenshot(path=str(OUT / 'overview.png'))
        state['battery'].update(charging=1, bat_ua=500000)
        expect(page.locator('.battery-watts')).to_have_text('· 2.0 W')
        expect(page.locator('.metric-card').last).to_contain_text('正在充电')
        state['battery']['bat_ua'] = None
        expect(page.locator('.battery-watts')).to_have_count(0)
        state['battery'].update(charging=2, bat_ua=-450000)
        page.evaluate("location.hash='params'")
        gauges = page.locator('.radio-gauge')
        expect(gauges).to_have_count(4)
        expect(page.get_by_role('meter')).to_have_count(4)
        assert page.locator('.radio-meter-track').first.evaluate('(node) => getComputedStyle(node).maskImage').startswith('linear-gradient('), 'segmentation mask missing'
        expect(gauges.nth(0).locator('.radio-value')).to_have_text('-99')
        expect(gauges.nth(3).locator('.radio-grade')).to_have_text('总功率')
        page.wait_for_timeout(350)
        page.screenshot(path=str(OUT / 'desktop.png'))
        page.locator('.panel').filter(has=page.get_by_text('当前服务小区', exact=True)).screenshot(path=str(OUT / 'serving.png'))
        # Exercise genuine data update / missing-value handling using the refresh button.
        state['net']['nr_rsrp'] = None
        state['net']['nr_snr'] = 0
        serving = page.locator('.panel').filter(has=page.get_by_text('当前服务小区', exact=True))
        serving.get_by_role('button', name='刷新', exact=False).click()
        expect(gauges.nth(0).locator('.radio-value')).to_have_text('—')
        expect(gauges.nth(0)).to_have_attribute('data-tone', 'unknown')
        expect(gauges.nth(2).locator('.radio-value')).to_have_text('0')
        state['net']['nr_rsrp'] = -99
        state['net']['nr_snr'] = 5.5
        serving.get_by_role('button', name='刷新', exact=False).click()
        expect(gauges.nth(0).locator('.radio-value')).to_have_text('-99')
        page.set_viewport_size({'width': 390, 'height': 900})
        page.wait_for_timeout(350)
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'), 'mobile overflow'
        boxes = [gauges.nth(i).bounding_box() for i in range(4)]
        assert boxes[0]['y'] == boxes[1]['y'] and boxes[2]['y'] > boxes[0]['y'], 'mobile 2x2 grid'
        page.screenshot(path=str(OUT / 'mobile.png'))
        for width in (320, 820):
            page.set_viewport_size({'width': width, 'height': 900})
            assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'), f'overflow at {width}'
            assert gauges.evaluate_all('nodes => nodes.every(node => node.scrollWidth <= node.clientWidth)'), f'gauge overflow at {width}'
        scheme = 'light'
        page.reload()
        page.get_by_label('管理密码', exact=False).fill('fixture-password')
        page.get_by_role('button', name='登录设备', exact=True).click()
        gauges.first.wait_for()
        expect(page.locator('html')).to_have_attribute('data-mantine-color-scheme', 'light')
        page.set_viewport_size({'width': 1440, 'height': 1000})
        page.wait_for_timeout(350)
        page.screenshot(path=str(OUT / 'light.png'))
        scheme = 'dark'
        theme_style = 'liquid-glass'
        page.reload()
        page.get_by_label('管理密码', exact=False).fill('fixture-password')
        page.get_by_role('button', name='登录设备', exact=True).click()
        gauges.first.wait_for()
        expect(page.locator('html')).to_have_attribute('data-theme-glass', 'on')
        assert gauges.nth(0).locator('.radio-value').evaluate('(node) => getComputedStyle(node).color') != gauges.nth(1).locator('.radio-value').evaluate('(node) => getComputedStyle(node).color')
        page.set_viewport_size({'width':390,'height':900})
        page.locator('.serving-cell-panel').screenshot(path=str(OUT / 'glass-mobile.png'))
        page.evaluate("location.hash='modem-features'")
        expect(page.locator('.app-header-current-title')).to_have_text('基带特性 · U50 Pro')
        # Long real page names and enlarged text must not push the controls to a second line.
        for width in (320,360,390,600,820,1440):
            page.set_viewport_size({'width':width,'height':900})
            for font_size in ('16px','20px'):
                page.evaluate('(size) => document.documentElement.style.fontSize=size', font_size)
                left = page.locator('.app-header-title-group').bounding_box()
                right = page.locator('.app-header-actions').bounding_box()
                assert left['x'] + left['width'] <= right['x'] + .5, (width,font_size,left,right)
                assert abs(left['y']+left['height']/2-right['y']-right['height']/2) < 1, (width,font_size,left,right)
                assert right['x'] + right['width'] <= width, (width,font_size,right)
                assert page.locator('.app-header-current-title').evaluate('(node) => node.getBoundingClientRect().height <= parseFloat(getComputedStyle(node).lineHeight)+1 && getComputedStyle(node).whiteSpace === "nowrap"'), (width,font_size,page.locator('.app-header-current-title').evaluate('(node) => ({html:node.outerHTML, height:node.getBoundingClientRect().height,lineHeight:getComputedStyle(node).lineHeight})'))
        page.set_viewport_size({'width':320,'height':900})
        page.locator('.app-header').screenshot(path=str(OUT / 'header-320.png'))
        assert not errors, errors
        browser.close()
        print('Signal UI: reference colors, meters, refresh, missing vs zero, responsive layout, dark/light/glass: PASS')
        print('Preview screenshots: ' + str(OUT))
finally:
    server.shutdown()
    server.server_close()
