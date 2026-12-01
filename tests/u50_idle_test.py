#!/usr/bin/env python3
"""U50 idle/foreground/SSE contract; temporary fixtures and localhost only."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

BINARY = str(Path(sys.argv[1] if len(sys.argv) > 1 else "rust/target/debug/zwrt-datad").resolve())

with tempfile.TemporaryDirectory(prefix="u50-idle-") as directory:
    folder = Path(directory)
    fixture = folder / "values.json"
    trace = folder / "calls.jsonl"
    values = {"model_name":"U50Pro", "lan_ipaddr":"192.168.0.1", "network_type":"LTE",
        "lte_rsrp":"-83", "lte_pci":"12", "wan_active_channel":"1650", "wan_active_band":"B3",
        "slot1_daily_rx_bytes":"120", "slot1_daily_tx_bytes":"30", "battery_vol_percent":"33",
        "wifi_onoff_state":"1", "admin_Password":"0"*64}
    fixture.write_text(json.dumps(values))

    class OEM(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(fixture.read_bytes())

        def log_message(self, *_args):
            pass

    oem = ThreadingHTTPServer(("127.0.0.1", 0), OEM)
    thread = threading.Thread(target=oem.serve_forever, daemon=True)
    thread.start()
    tool = '''#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
with open(os.environ['MOCK_CALLS'],'a') as f:
 f.write(json.dumps([Path(sys.argv[0]).name,sys.argv[1:]])+'\\n')
name=Path(sys.argv[0]).name
if name=='cfg':
 values=json.loads(Path(os.environ['MOCK_VALUES']).read_text())
 if sys.argv[1:] == ['show']:
  print('\\n'.join(k+'='+v for k,v in values.items()))
 elif len(sys.argv)==3 and sys.argv[1]=='get':
  print(values.get(sys.argv[2],''))
 else: sys.exit(1)
elif name=='ip':
 assert sys.argv[1:]==['-o','addr','show'],sys.argv
 print('2: bridge0 inet 192.168.0.1/24 scope global bridge0')
 print('3: rmnet_data0 inet 10.0.0.2/24 scope global rmnet_data0')
'''
    for name in ("cfg", "ip", "iw"):
        path = folder / name
        path.write_text(tool)
        path.chmod(0o700)
    root = folder / "root"
    for name, content in {
        "sys/class/net/bridge0/flags":"0x1", "sys/class/net/rmnet_data0/flags":"0x1",
        "sys/class/power_supply/battery_zte/capacity_mbb":"33",
        "sys/class/power_supply/battery/status":"Discharging",
    }.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = {**os.environ, "MOCK_CALLS":str(trace), "MOCK_VALUES":str(fixture),
        "ZWRT_DATAD_U50_CFG_BIN":str(folder/"cfg"), "ZWRT_DATAD_U50_IP_BIN":str(folder/"ip"),
        "ZWRT_DATAD_U50_IW_BIN":str(folder/"iw"), "ZWRT_DATAD_U50_ROOT":str(root),
        "ZWRT_DATAD_OTA_DISABLE_AUTO":"1"}
    process = subprocess.Popen([BINARY, "--u50-model", "u50pro", "--u50-loopback-only",
        "--disable-devui", "--u50-data-dir", str(folder/"data"), "--port", str(port),
        "--u50-goform-url", f"http://127.0.0.1:{oem.server_port}/goform/goform_get_cmd_process"],
        env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)

    def request(route):
        return urllib.request.urlopen(f"http://127.0.0.1:{port}{route}", timeout=8)

    def calls():
        return [json.loads(s) for s in trace.read_text().splitlines()] if trace.exists() else []

    def count(name, args=None):
        return sum(c[0] == name and (args is None or c[1] == args) for c in calls())

    try:
        for _ in range(80):
            try:
                with request("/healthz") as response:
                    assert response.read() == b"ok\n"
                break
            except OSError:
                assert process.poll() is None
                time.sleep(0.1)
        else:
            raise AssertionError("fixture did not start")
        initial = count("cfg", ["show"])
        initial_ip, initial_iw = count("ip"), count("iw")
        time.sleep(6)
        assert count("cfg", ["show"]) == initial, calls()
        assert count("ip") == initial_ip and count("iw") == initial_iw
        values["lte_rsrp"] = "-95"
        fixture.write_text(json.dumps(values))
        with request("/state") as response:
            state = json.load(response)
        assert state["net"]["lte_rsrp"] == -95, state["net"]
        assert state["interfaces"]["wan4"]["ipv4"][0]["address"] == "10.0.0.2"
        assert count("cfg", ["show"]) > initial
        with request("/events") as events:
            assert events.readline().startswith(b"event:")
            before = count("cfg", ["show"])
            time.sleep(17)  # Outlive the last /state read's 15-second grace.
            assert count("cfg", ["show"]) >= before + 10
        time.sleep(3)  # Allow one in-flight sample and disconnect detection.
        stopped = count("cfg", ["show"])
        stopped_ip, stopped_iw = count("ip"), count("iw")
        time.sleep(6)
        assert count("cfg", ["show"]) == stopped
        assert count("ip") == stopped_ip and count("iw") == stopped_iw
        assert count("ip") == count("cfg", ["show"]), calls()
        print("U50 IDLE OK: no full polling; fresh first read; SSE keeps sampling; close returns to idle; one IP query/sample")
    finally:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)
        oem.shutdown()
        oem.server_close()
