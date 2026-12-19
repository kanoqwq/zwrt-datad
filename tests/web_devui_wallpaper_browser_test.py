"""Saved wallpaper preview against production bundles. All device operations are fake."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit
import base64
import gzip
import json
import struct
import threading
import zlib
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / 'web/dist'
OUT = ROOT / 'build/reports/devui-wallpaper-preview'
OUT.mkdir(parents=True, exist_ok=True)
PREFIX = '/fixture/device'
TOKEN = 'f' * 48
ASSETS = {route: (DIST / file, mime) for route, file, mime in json.loads((DIST/'asset-manifest.json').read_text())}

def png(color):
    def chunk(kind, data):
        return struct.pack('>I', len(data))+kind+data+struct.pack('>I', zlib.crc32(kind+data)&0xffffffff)
    rows = b''.join(b'\0'+bytes(color)*240 for _ in range(320))
    return b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR', struct.pack('>IIBBBBB',240,320,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(rows))+chunk(b'IEND',b'')

image = png((35,140,190))
wallpaper = {'custom':True, 'format':'png','bytes':len(image),'updated_at':1,'dim':28,'blur':46,'liquid_glass':True,'theme_color':'#38d0ff','surface_color':'#161e2c'}
fail_read = fail_write = False
trace = []

class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_): pass
    def reply(self, data, status=200, mime='application/json'):
        raw = data if isinstance(data,bytes) else json.dumps(data).encode()
        self.send_response(status); self.send_header('Content-Type',mime); self.send_header('Content-Length',str(len(raw))); self.end_headers(); self.wfile.write(raw)
    def do_GET(self):
        path = urlsplit(self.path).path.removeprefix(PREFIX)
        if path.startswith('/ui/'):
            asset = ASSETS.get(path)
            return self.reply(gzip.decompress(asset[0].read_bytes()),mime=asset[1]) if asset else self.reply({},404)
        if path == '/ui-theme': return self.reply({'configured':True,'colorScheme':'dark'})
        if self.headers.get('Authorization') != 'Bearer '+TOKEN: return self.reply({},401)
        if path == '/state': return self.reply({'device':{'model_name':'MU5120'},'datad':{'version':'99999'},'net':{},'sim':{},'battery':{},'wlan':{},'traffic':{},'system':{}})
        if path == '/capabilities': return self.reply({'controls':['devui.status','devui.wallpaper.get','devui.wallpaper.set']})
        return self.reply({'ok':True})
    def do_POST(self):
        global image
        path=urlsplit(self.path).path.removeprefix(PREFIX)
        body=json.loads(self.rfile.read(int(self.headers.get('Content-Length','0'))) or '{}')
        if path == '/auth/login':
            assert self.headers.get('Authorization') == 'Basic '+base64.b64encode(b'admin:fixture-password').decode()
            return self.reply({'ok':True,'access_token':TOKEN})
        if self.headers.get('Authorization') != 'Bearer '+TOKEN: return self.reply({},401)
        assert path == '/control', path
        action=body['action']; params=body.get('params',{});trace.append(action)
        if action == 'devui.wallpaper.get':
            if fail_read: return self.reply({'ok':False,'error':{'message':'preview read failed'}},502)
            result={'custom':wallpaper['custom'],'mime':'image/png','image_base64':base64.b64encode(image).decode()}
        elif action in ('devui.status','devui.wallpaper.set'):
            if action.endswith('.set'):
                if fail_write: return self.reply({'ok':False,'error':{'message':'wallpaper write failed'}},502)
                if params.get('clear'):
                    wallpaper.update(custom=False,dim=28,blur=46,liquid_glass=True,theme_color='#38d0ff',surface_color='#161e2c');wallpaper['updated_at']+=1
                else:
                    if params.get('image_base64'):
                        image=base64.b64decode(params['image_base64'].split(',')[-1]);wallpaper.update(custom=True,bytes=len(image));wallpaper['updated_at']+=1
                    wallpaper.update(dim=params['dim'],blur=params['blur'])
                    if 'liquid_glass' in params: wallpaper['liquid_glass']=params['liquid_glass']
                    if 'theme_color' in params: wallpaper['theme_color']=params['theme_color']
                    if 'surface_color' in params: wallpaper['surface_color']=params['surface_color']
            result={'supported':True,'installed':True,'running':False,'autostart':False,'assets':{'font':True},'wallpaper':dict(wallpaper)}
        elif action == 'devui.nes.list': result={'roms':[],'count':0}
        else: raise AssertionError('unexpected action '+action)
        return self.reply({'ok':True,'result':result})

server=ThreadingHTTPServer(('127.0.0.1',0),Handler)
threading.Thread(target=server.serve_forever,daemon=True).start()
try:
    with sync_playwright() as p:
        browser=p.chromium.launch(headless=True)
        page=browser.new_page(viewport={'width':1280,'height':1000})
        page.set_default_timeout(12000)
        errors=[];page.on('pageerror',lambda error:errors.append(str(error)))
        def login():
            page.get_by_label('管理密码',exact=False).fill('fixture-password')
            page.get_by_role('button',name='登录设备',exact=True).click()
        def pick(color):
            page.locator('input[type=file][accept*="image/png"]').set_input_files({'name':'fixture.png','mimeType':'image/png','buffer':png(color)})
            page.get_by_role('button',name='上传并生效',exact=True).wait_for()
        page.goto(f'http://127.0.0.1:{server.server_port}{PREFIX}/ui/#devui');login()
        preview=page.get_by_role('img',name='DevUI 壁纸预览',exact=True)
        expect(preview).to_have_attribute('src','data:image/png;base64,'+base64.b64encode(image).decode())
        assert preview.evaluate('(node)=>node.complete&&node.naturalWidth===240')
        reads=trace.count('devui.wallpaper.get');page.wait_for_timeout(400)
        assert reads==trace.count('devui.wallpaper.get')==1, 'preview must not poll'
        page.get_by_role('button',name='保存效果参数',exact=True).click()
        expect(page.get_by_role('button',name='保存效果参数',exact=True)).to_be_enabled()
        assert trace.count('devui.wallpaper.get')==1, 'style-only edits must not download the image again'
        glass=page.get_by_role('switch',name='液态玻璃效果',exact=True)
        color=page.get_by_label('强调色',exact=True)
        surface=page.get_by_label('全局主题色',exact=True)
        expect(glass).to_be_checked();glass.press('Space')
        page.locator('.mantine-Slider-root[aria-label="液态玻璃模糊度"]').press('ArrowRight')
        expect(page.get_by_text('46%',exact=True)).to_be_visible()
        color.fill('#zzzzzz')
        expect(page.get_by_role('button',name='保存效果参数',exact=True)).to_be_disabled()
        color.fill('#9f7aea');color.press('Tab')
        surface.fill('#nope');expect(page.get_by_role('button',name='保存效果参数',exact=True)).to_be_disabled()
        surface.fill('#243b53');surface.press('Tab')
        page.get_by_role('button',name='保存效果参数',exact=True).click()
        expect(page.get_by_role('button',name='保存效果参数',exact=True)).to_be_enabled()
        assert wallpaper['liquid_glass'] is False and wallpaper['theme_color']=='#9f7aea'
        assert wallpaper['surface_color']=='#243b53'
        pane=page.get_by_test_id('devui-wallpaper-preview').locator('div').filter(has=page.get_by_text('当前自定义',exact=True)).last
        assert pane.evaluate('(el)=>getComputedStyle(el).backdropFilter')=='none'
        assert pane.evaluate('(el)=>getComputedStyle(el).backgroundColor')=='rgba(36, 59, 83, 0.5)', pane.evaluate('(el)=>({color:getComputedStyle(el).backgroundColor,html:el.outerHTML})')
        assert trace.count('devui.wallpaper.get')==1
        page.reload();login()
        expect(glass).not_to_be_checked();expect(color).to_have_value('#9f7aea');expect(surface).to_have_value('#243b53')
        expect(preview).to_be_visible()
        page.locator('.panel').filter(has=page.get_by_text('自定义壁纸与液态玻璃',exact=True)).screenshot(path=str(OUT/'saved.png'))
        pick((200,80,130));page.get_by_role('button',name='上传并生效',exact=True).click()
        page.get_by_role('button',name='保存效果参数',exact=True).wait_for()
        expect(preview).to_have_attribute('src','data:image/png;base64,'+base64.b64encode(image).decode())
        page.reload();login()
        expect(preview).to_have_attribute('src','data:image/png;base64,'+base64.b64encode(image).decode())
        fail_write=True;pick((70,170,110));pending=preview.get_attribute('src')
        page.get_by_role('button',name='上传并生效',exact=True).click()
        page.get_by_text('wallpaper write failed',exact=False).wait_for()
        expect(preview).to_have_attribute('src',pending)
        expect(page.get_by_role('button',name='上传并生效',exact=True)).to_be_enabled()
        fail_write=False;fail_read=True
        page.evaluate("location.hash='settings'");page.get_by_role('heading',name='设置',exact=True).wait_for()
        page.evaluate("location.hash='devui'")
        page.get_by_role('button',name='重试预览',exact=True).wait_for()
        fail_read=False;page.get_by_role('button',name='重试预览',exact=True).click()
        expect(preview).to_have_attribute('src','data:image/png;base64,'+base64.b64encode(image).decode())
        for width in (320,390):
            page.set_viewport_size({'width':width,'height':900})
            page.wait_for_timeout(150)
            assert page.evaluate('document.documentElement.scrollWidth<=innerWidth'), (width,page.evaluate('Array.from(document.querySelectorAll("body *")).filter(node=>node.getBoundingClientRect().right>innerWidth+1).slice(-12).map(node=>({tag:node.tagName,cls:node.className,text:node.textContent.slice(0,70),width:node.getBoundingClientRect().width,right:node.getBoundingClientRect().right}))'))
        page.locator('.panel').filter(has=page.get_by_text('自定义壁纸与液态玻璃',exact=True)).screenshot(path=str(OUT/'mobile.png'))
        page.get_by_role('button',name='恢复默认',exact=True).click()
        expect(preview).to_have_count(0)
        expect(page.get_by_test_id('devui-wallpaper-preview')).to_contain_text('默认壁纸')
        expect(glass).to_be_checked();expect(color).to_have_value('#38d0ff');expect(surface).to_have_value('#161e2c')
        glass.press('Space');color.fill('#fb923c');color.press('Tab')
        page.get_by_role('button',name='保存效果参数',exact=True).click()
        expect(page.get_by_text('屏幕显示效果已更新',exact=True)).to_be_visible()
        assert wallpaper['custom'] is False and wallpaper['theme_color']=='#fb923c' and wallpaper['liquid_glass'] is False
        assert not errors,errors
        browser.close()
        print('DevUI wallpaper browser: saved preview, upload/re-entry, read retry, failed-write retention, no polling, reset, 320/390px: PASS')
finally:
    server.shutdown();server.server_close()
