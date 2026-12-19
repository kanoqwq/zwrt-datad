"""Browser-only fixture: no datad binary, device, or real EFS access."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import base64
import gzip
import json
import threading
from urllib.parse import urlsplit
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / 'web/dist'
PREFIX = '/fixture/device'
TOKEN = 'f' * 48
assets = {route: (DIST / file, mime) for route, file, mime in json.loads((DIST/'asset-manifest.json').read_text())}
names = ['5G 下载优化（256QAM）','5G 信道测量优化（32 端口 CSI-RS）','5G 多天线优化（MIMO）','5G 上传优化（256QAM）','多载波上行探测优化（SRS）','弱信号驻网优化','弱信号选网优化','旧版弱网配置（仅恢复）']
items = [dict(id=id,label=name,description='用途说明：'+name,key='fixture_feature_'+str(id),group='NR RRC' if id <= 5 else '弱信号优化',path='/nv/item_files/modem/nr5g/'+('RRC' if id <= 5 or id==10 else 'rrc')+'/fixture_'+str(id),hex='b5ffffff' if id==10 else '010100',experimental_path=False,restore_only=id==8) for id,name in zip([1,2,3,4,5,7,10,8],names)]
states = {f['id']:dict(id=f['id'],state='absent',backup=False,managed=False,recovery_required=False) for f in items}
trace = []
fail_writes = False

class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_): pass
    def reply(self, data, status=200, mime='application/json'):
        raw = data if isinstance(data,bytes) else json.dumps(data).encode()
        self.send_response(status); self.send_header('Content-Type',mime); self.send_header('Content-Length',str(len(raw))); self.send_header('Cache-Control','no-store'); self.end_headers(); self.wfile.write(raw)
    def do_GET(self):
        path = urlsplit(self.path).path.removeprefix(PREFIX)
        if path.startswith('/ui/'):
            asset = assets.get(path)
            if asset: return self.reply(gzip.decompress(asset[0].read_bytes()),mime=asset[1])
            return self.reply({},404)
        if self.headers.get('Authorization') != 'Bearer '+TOKEN: return self.reply({'ok':False},401)
        trace.append(('GET',path))
        if path == '/capabilities': return self.reply({'controls':['devui.status']})
        if path == '/state': return self.reply({'device':{'model_name':'MU5120'},'net':{'type':'SA'},'sim':{},'system':{},'datad':{'version':'99999'},'wlan':{},'traffic':{}})
        if path == '/efs/status': return self.reply({'ok':True,'available':True})
        if path == '/modem-features': return self.reply({'ok':True,'available':True,'worker':{'available':True},'items':items})
        if path == '/modem-features/state': return self.reply({'ok':True,'items':list(states.values())})
        return self.reply({'ok':True,'entries':[]})
    def do_POST(self):
        path = urlsplit(self.path).path.removeprefix(PREFIX)
        body = json.loads(self.rfile.read(int(self.headers.get('Content-Length','0'))) or '{}')
        if path == '/auth/login':
            assert self.headers.get('Authorization') == 'Basic '+base64.b64encode(b'admin:fixture-password').decode()
            return self.reply({'ok':True,'access_token':TOKEN})
        if self.headers.get('Authorization') != 'Bearer '+TOKEN: return self.reply({'ok':False},401)
        trace.append(('POST',path,body))
        if path.startswith('/modem-features/'):
            if fail_writes: return self.reply({'ok':False,'error':{'message':'fixture write failed'}},502)
            ids = list(states) if body.get('all') else body['ids']
            for id in ids: states[id]['state'] = 'applied' if path.endswith('apply') else 'absent'
            return self.reply({'ok':True,'results':[{'id':id,'state':states[id]['state']} for id in ids],'reboot_required':True})
        return self.reply({'ok':True,'result':{}})

server = ThreadingHTTPServer(('127.0.0.1',0),Handler)
threading.Thread(target=server.serve_forever,daemon=True).start()
try:
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        page = browser.new_page(viewport={'width':1280,'height':900})
        page.set_default_timeout(12000)
        errors = []; page.on('pageerror',lambda e:errors.append(str(e)))
        page.goto(f'http://127.0.0.1:{server.server_port}{PREFIX}/ui/')
        page.get_by_label('管理密码',exact=False).fill('fixture-password')
        page.get_by_role('button',name='登录设备',exact=True).click()
        page.get_by_role('button',name='设置',exact=True).first.wait_for()
        page.evaluate("location.hash='modem-features'")
        toggle = page.get_by_role('switch',name=names[0],exact=True)
        expect(toggle).to_be_enabled()
        expect(page.get_by_role('switch')).to_have_count(7)
        expect(page.get_by_text(names[-1],exact=True)).not_to_be_visible()
        assert len([t for t in trace if t[1]=='/modem-features/state']) == 1
        page.get_by_text(items[0]['description'],exact=True).wait_for()
        expect(page.get_by_text(items[0]['key'],exact=True)).not_to_be_visible()
        page.get_by_role('button',name='配置详情',exact=True).first.click()
        expect(page.get_by_role('dialog').get_by_text(items[0]['key'],exact=True)).to_be_visible()
        page.get_by_role('dialog').get_by_role('button',name='关闭',exact=True).click()
        expect(page.get_by_role('dialog')).not_to_be_visible()
        toggle.press('Space'); dialog=page.get_by_role('dialog')
        expect(dialog.get_by_role('button',name='确认写入',exact=False)).to_be_enabled(timeout=1000)
        dialog.get_by_role('button',name='取消',exact=True).click()
        assert not any(t[0]=='POST' and t[1].startswith('/modem-features/') for t in trace)
        toggle.press('Space')
        confirm=dialog.get_by_role('button',name='确认写入',exact=False)
        expect(confirm).to_be_enabled(timeout=1000); confirm.click()
        expect(toggle).to_be_checked()
        expect(toggle).to_be_enabled()
        assert len([t for t in trace if t[:2]==('POST','/modem-features/apply')])==1
        toggle.press('Space'); confirm=dialog.get_by_role('button',name='确认恢复',exact=False)
        expect(confirm).to_be_enabled(timeout=1000); confirm.click()
        expect(toggle).not_to_be_checked()
        expect(toggle).to_be_enabled()
        experimental = page.get_by_role('switch',name=names[5],exact=True)
        experimental.press('Space')
        dialog.get_by_role('button',name='确认写入',exact=True).click()
        expect(experimental).to_be_checked()
        expect(experimental).to_be_enabled()
        assert ('POST','/modem-features/apply',{'ids':[7]}) in trace
        selection=page.get_by_role('switch',name=names[-2],exact=True)
        selection.press('Space')
        expect(dialog.get_by_text(items[-2]['path'],exact=True)).to_be_visible()
        dialog.get_by_role('button',name='确认写入',exact=True).click()
        expect(selection).to_be_checked(); expect(selection).to_be_enabled()
        assert ('POST','/modem-features/apply',{'ids':[10]}) in trace
        selection.press('Space')
        dialog.get_by_role('button',name='确认恢复',exact=True).click()
        expect(selection).not_to_be_checked(); expect(selection).to_be_enabled()
        assert ('POST','/modem-features/restore',{'ids':[10]}) in trace
        states[8].update(state='applied',managed=True)
        page.get_by_role('button',name='刷新状态',exact=True).click()
        legacy_restore=page.get_by_role('button',name='恢复旧配置',exact=True)
        expect(legacy_restore).to_be_enabled()
        expect(page.get_by_role('switch',name=names[-1],exact=True)).to_have_count(0)
        legacy_restore.click()
        dialog.get_by_role('button',name='确认恢复',exact=True).click()
        expect(legacy_restore).not_to_be_visible()
        expect(toggle).to_be_enabled()
        assert ('POST','/modem-features/restore',{'ids':[8]}) in trace
        assert not any(t[0]=='POST' and t[1]=='/modem-features/apply' and 8 in t[2].get('ids',[]) for t in trace)
        fail_writes=True
        toggle.press('Space'); confirm=dialog.get_by_role('button',name='确认写入',exact=False)
        expect(confirm).to_be_enabled(timeout=1000); confirm.click()
        page.get_by_text('fixture write failed',exact=False).wait_for()
        expect(toggle).to_be_disabled()
        assert len([t for t in trace if t[:2]==('POST','/modem-features/apply')])==4
        page.set_viewport_size({'width':390,'height':844})
        page.wait_for_timeout(300)
        assert page.evaluate('document.documentElement.scrollWidth <= innerWidth'), 'mobile horizontal overflow'
        assert not errors, errors
        browser.close()
        print('Modem features browser: automatic initial read, immediate confirm/cancel, apply/restore, failure without replay, mobile layout: PASS')
finally:
    server.shutdown(); server.server_close()
