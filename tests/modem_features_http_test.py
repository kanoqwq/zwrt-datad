#!/usr/bin/env python3
"""U50-only feature API with a persistent fake EFS worker; no real modem access."""
import concurrent.futures
import hashlib
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

BIN = str(Path(sys.argv[1] if len(sys.argv) > 1 else 'rust/target/debug/zwrt-datad').resolve())
TOKEN = 'modem-feature-test-token'

WORKER = r'''#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
root = Path(os.environ['ZWRT_DATAD_EFS_TEST_CONFIG']).parent
config_path = root/'scenario'
config = json.loads(config_path.read_text())
db_path = root/'files.json'
db = json.loads(db_path.read_text())
cmd, path = sys.argv[3:5]
with (root/'operations.jsonl').open('a') as trace:
    trace.write(json.dumps([cmd,path])+'\n')
dirs_path = root/'directories.json'
dirs = json.loads(dirs_path.read_text())
def reply(ok, data=None, code='EFS_ERROR', errno=5):
    print(json.dumps({'ok':ok,'command':cmd,'data':data or {},'error':{'code':code,'efs_errno':errno,'message':'injected EFS failure'}}))
    sys.exit(0 if ok else 1)
if config.get('delay'): time.sleep(config['delay'])
if cmd == 'stat':
    if config.get('missing_parent') == path: reply(False, errno=2)
    if config.get('stat_error') == path: reply(False, errno=13)
    if path not in dirs: reply(False, errno=2)
    kind = dirs[path]
    reply(True, {'type':kind,'mode':{'directory':0o40755,'file':0o100644,'symlink':0o120777}[kind]})
if cmd == 'mkdir':
    if config.get('missing_parent') == path or config.get('mkdir_error') == path:
        reply(False, code='UNSAFE_PATH')
    if path in dirs: reply(False, errno=17)
    if path.rsplit('/',1)[0] not in dirs: reply(False, errno=2)
    if not config.get('mkdir_no_effect'):
        dirs[path] = 'directory'; dirs_path.write_text(json.dumps(dirs))
    reply(True)
if cmd == 'read':
    if path not in db: reply(False, errno=2)
    n, offset = map(int, sys.argv[5:7])
    raw = bytes.fromhex(db[path]); data = raw[offset:offset+n]
    reply(True, {'hex':data.hex(),'bytes':len(data),'eof':offset+len(data)>=len(raw),'next_offset':offset+len(data)})
if cmd == 'write-file':
    if path.rsplit('/',1)[0] not in dirs: reply(False, code='UNSAFE_PATH')
    if config.get('missing_parent') and path.startswith(config['missing_parent']+'/'):
        reply(False, code='UNSAFE_PATH')
    value = Path(sys.argv[5]).read_bytes().hex()
    fault = config.get('fault')
    db[path] = value + ('ff' if fault == 'mismatch' else '')
    db_path.write_text(json.dumps(db))
    if fault:
        if fault != 'rollback_failure':
            config['fault'] = None; config_path.write_text(json.dumps(config))
        if fault != 'mismatch': reply(False)
    reply(True, {'bytes':len(value)//2})
if cmd == 'rm':
    if config.get('missing_parent') and path.startswith(config['missing_parent']+'/'):
        reply(False, code='UNSAFE_PATH')
    if config.get('fault') == 'rollback_failure': reply(False)
    db.pop(path, None); db_path.write_text(json.dumps(db)); reply(True)
reply(False, code='INVALID_ARGUMENT')
'''

def port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0)); return s.getsockname()[1]

def request(p, path, payload=None, authenticated=True):
    c = http.client.HTTPConnection('127.0.0.1', p, timeout=40)
    headers = {'Authorization': 'Bearer '+TOKEN} if authenticated else {}
    if payload is not None: headers['Content-Type'] = 'application/json'
    c.request('POST' if payload is not None else 'GET', path, json.dumps(payload) if payload is not None else None, headers)
    r = c.getresponse(); body = r.read(); status = r.status
    assert r.getheader('Cache-Control') == 'no-store', (path, r.getheaders())
    c.close()
    return status, json.loads(body)

with tempfile.TemporaryDirectory(prefix='datad-modem-features-') as tmp:
    root = Path(tmp); data = root/'data'; data.mkdir(mode=0o700)
    scenario = root/'scenario'; scenario.write_text('{}')
    files = root/'files.json'; files.write_text('{}')
    directories = root/'directories.json'
    anchor = '/nv/item_files/modem'
    nr = anchor+'/nr5g'
    directories.write_text(json.dumps({p:'directory' for p in [anchor,nr,nr+'/RRC',nr+'/rrc']}))
    token = root/'token'; token.write_text(TOKEN); token.chmod(0o600)
    worker = root/'worker'; worker.write_text(WORKER); worker.chmod(0o700)
    cfg = root/'cfg'; cfg.write_text('#!/bin/sh\ncase "$1:$2" in get:model_name) echo MU5120;; get:lan_ipaddr) echo 127.0.0.1;; get:admin_Password) echo '+hashlib.sha256(b'fixture-password').hexdigest()+';; show:*) printf "model_name=MU5120\\nlan_ipaddr=127.0.0.1\\n";; *) echo "";; esac\n'); cfg.chmod(0o700)
    local, lan = port(), port()
    env = {**os.environ, 'ZWRT_DATAD_U50_CFG_BIN':str(cfg), 'ZWRT_DATAD_OTA_DISABLE_AUTO':'1', 'ZWRT_DATAD_EFS_TEST_WORKER':str(worker), 'ZWRT_DATAD_EFS_TEST_CONFIG':str(scenario)}
    log = open(root/'datad.log','w+')
    proc = subprocess.Popen([BIN,'--u50-model','u50pro','--u50-goform-url','http://127.0.0.1:1/goform/goform_get_cmd_process','--u50-data-dir',str(data),'--bind','127.0.0.1','--port',str(local),'--lan-bind','127.0.0.1','--lan-port',str(lan),'--auth-token-file',str(token)],env=env,stdout=log,stderr=log)
    try:
        for _ in range(150):
            try:
                if request(local,'/modem-features')[0] == 200: break
            except (OSError, http.client.HTTPException): pass
            if proc.poll() is not None: log.seek(0); raise AssertionError(log.read())
            time.sleep(.1)
        else: raise AssertionError('startup timeout')
        for p in (local, lan):
            for path, body in [('/modem-features',None),('/modem-features/state',None),('/modem-features/apply',{'ids':[1]}),('/modem-features/restore',{'all':True})]:
                assert request(p,path,body,False)[0] == 401
        status, catalog = request(local,'/modem-features'); assert status == 200 and catalog['available']
        recipes = {f['id']:f for f in catalog['items']}
        assert set(recipes) == {1,2,3,4,5,7,8,10}
        assert recipes[8]['restore_only'] is True
        assert {id for id,r in recipes.items() if not r['restore_only']} == {1,2,3,4,5,7,10}
        assert len(bytes.fromhex(recipes[2]['hex'])) == 195
        assert recipes[7]['hex'] == '4b000000'
        assert recipes[10]['hex'] == 'b5ffffff' and not recipes[10]['restore_only']
        def state():
            status, body = request(local,'/modem-features/state'); assert status == 200, body
            return {s['id']:s for s in body['items']}
        def mutate(ids, restore=False): return request(local,'/modem-features/'+('restore' if restore else 'apply'),{'ids':ids})
        def db(): return json.loads(files.read_text())
        for payload in [{'ids':[]},{'ids':[1,1]},{'ids':[0]},{'ids':[6]},{'ids':[8]},{'ids':[9]},{'ids':[1],'path':'/'},{'ids':[1],'mirror_sim2':True}]:
            assert request(local,'/modem-features/apply',payload)[0] == 400
        assert all(s['state']=='absent' for s in state().values())
        # Missing uppercase/lowercase and intermediate directories are created
        # only on explicit writes. A state read must never create anything.
        directories.write_text(json.dumps({anchor:'directory'}))
        before_ops = (root/'operations.jsonl').read_text().splitlines()
        state()
        state_ops = [json.loads(line) for line in (root/'operations.jsonl').read_text().splitlines()[len(before_ops):]]
        assert state_ops and all(cmd == 'read' for cmd,_ in state_ops)
        assert json.loads(directories.read_text()) == {anchor:'directory'}
        assert mutate([1,7])[0] == 200
        assert json.loads(directories.read_text()) == {p:'directory' for p in [anchor,nr,nr+'/RRC',nr+'/rrc']}
        ops = [json.loads(line) for line in (root/'operations.jsonl').read_text().splitlines()]
        assert [p for cmd,p in ops if cmd=='mkdir'] == [nr,nr+'/RRC',nr+'/rrc']
        for id in [1,7]:
            assert db()[recipes[id]['path']] == recipes[id]['hex']
        assert mutate([1,7],True)[0] == 200
        assert nr+'/rrc' in json.loads(directories.read_text())  # Never delete directories on restore.
        # Upgrade the old short NR threshold without making it the new backup.
        content=db(); content[recipes[7]['path']]='4b'; files.write_text(json.dumps(content))
        journal7=data/'modem-feature'/'backup'/'7.json'
        journal7.write_text(json.dumps({'version':1,'original':None,'active':True,'pending':False}))
        assert mutate([7])[0] == 200 and db()[recipes[7]['path']] == '4b000000'
        assert json.loads(journal7.read_text())['original'] is None
        assert mutate([7],True)[0] == 200 and recipes[7]['path'] not in db()
        # Retired ID 8 only restores its ORIGINAL lowercase path. Never redirect
        # its old journal or delete the real uppercase firmware configuration.
        real_threshold=nr+'/RRC/rxlevmin_threshold'
        assert recipes[10]['path'] == real_threshold
        content=db();content[real_threshold]='baffffff';content[recipes[8]['path']]='4b';files.write_text(json.dumps(content))
        journal8=data/'modem-feature'/'backup'/'8.json'
        journal8.write_text(json.dumps({'version':1,'original':None,'active':True,'pending':False}))
        journal8.chmod(0o600)
        assert mutate([10])[0] == 200 and db()[real_threshold]=='b5ffffff'
        journal10=data/'modem-feature'/'backup'/'10.json'
        assert json.loads(journal10.read_text())['original']=='baffffff'
        assert mutate([8])[0] == 400
        assert mutate([8],True)[0] == 200
        assert recipes[8]['path'] not in db() and db()[real_threshold]=='b5ffffff'
        content=db();content[recipes[8]['path']]='4b';files.write_text(json.dumps(content))
        journal8.write_text(json.dumps({'version':1,'original':'1122','active':True,'pending':False}))
        assert mutate([8],True)[0] == 200
        assert db()[recipes[8]['path']]=='1122' and db()[real_threshold]=='b5ffffff'
        assert mutate([10],True)[0] == 200
        assert db()[real_threshold]=='baffffff' and db()[recipes[8]['path']]=='1122'
        # A regular file or symlink at the parent is never accepted or replaced.
        for kind in ['file','symlink']:
            dirs = json.loads(directories.read_text()); dirs[nr+'/rrc'] = kind
            directories.write_text(json.dumps(dirs))
            before_ops = len((root/'operations.jsonl').read_text().splitlines())
            code, failed = mutate([7]); assert code == 403 and failed['recovery']['verified'], failed
            new_ops = [json.loads(line) for line in (root/'operations.jsonl').read_text().splitlines()[before_ops:]]
            assert not any(cmd in ['mkdir','write-file','rm'] for cmd,_ in new_ops)
            assert recipes[7]['path'] not in db()
            assert json.loads(directories.read_text())[nr+'/rrc'] == kind
        dirs[nr+'/rrc'] = 'directory'; directories.write_text(json.dumps(dirs))
        # Creating the directory must be followed by a successful stat; never
        # continue to write on denied mkdir, denied stat, or missing anchor.
        for scenario_value, expected in [({'stat_error':nr+'/rrc'},403), ({'mkdir_error':nr+'/rrc'},403), ({'mkdir_no_effect':True},502), ({},404)]:
            dirs = {p:'directory' for p in [anchor,nr,nr+'/RRC']}
            if not scenario_value: dirs.pop(anchor)
            directories.write_text(json.dumps(dirs)); scenario.write_text(json.dumps(scenario_value))
            before_ops = len((root/'operations.jsonl').read_text().splitlines())
            code, failed = mutate([7]); assert code == expected and failed['recovery']['verified'], failed
            new_ops = [json.loads(line) for line in (root/'operations.jsonl').read_text().splitlines()[before_ops:]]
            assert not any(cmd in ['write-file','rm'] for cmd,_ in new_ops)
            assert recipes[7]['path'] not in db()
        scenario.write_text('{}')
        directories.write_text(json.dumps({p:'directory' for p in [anchor,nr,nr+'/RRC',nr+'/rrc']}))
        assert mutate([1,7])[0] == 200
        assert db()[recipes[1]['path']] == recipes[1]['hex']
        assert mutate([1])[0] == 200  # Repeat apply cannot overwrite original absence.
        assert mutate([1],True)[0] == 200 and state()[1]['state'] == 'absent'
        original = 'aabbccddeeff'
        content = db(); content[recipes[2]['path']] = original; files.write_text(json.dumps(content))
        assert mutate([2])[0] == 200
        assert mutate([2])[0] == 200
        assert mutate([2],True)[0] == 200
        assert db()[recipes[2]['path']] == original and state()[2]['state']=='backup_restored'
        # Fixing 196 -> 195 bytes must retain the pre-first-apply original.
        content=db();content[recipes[2]['path']]='010100ffffff'+'00'*190;files.write_text(json.dumps(content))
        journal2=data/'modem-feature'/'backup'/'2.json'
        journal2.write_text(json.dumps({'version':1,'original':original,'active':True,'pending':False}))
        assert mutate([2])[0] == 200 and len(bytes.fromhex(db()[recipes[2]['path']])) == 195
        assert json.loads(journal2.read_text())['original'] == original
        assert mutate([2],True)[0] == 200 and db()[recipes[2]['path']] == original
        for fault in ['write_error','mismatch']:
            scenario.write_text(json.dumps({'fault':fault}))
            code, failed = mutate([3]); assert code == 502 and failed['recovery']['verified'], failed
            assert recipes[3]['path'] not in db()
            scenario.write_text(json.dumps({'fault':fault}))
            code, failed = mutate([2]); assert code == 502 and failed['recovery']['verified'], failed
            assert db()[recipes[2]['path']] == original
        scenario.write_text(json.dumps({'fault':'rollback_failure'}))
        code, failed = mutate([4]); assert code == 502 and not failed['recovery']['verified']
        assert state()[4]['recovery_required'] and mutate([4])[0] == 409
        scenario.write_text('{}'); assert mutate([4],True)[0] == 200
        missing_parent = recipes[5]['path'].rsplit('/',1)[0]
        scenario.write_text(json.dumps({'missing_parent':missing_parent}))
        code, failed = mutate([5])
        assert code == 403 and failed['recovery']['verified'], failed
        assert not state()[5]['recovery_required']
        # Reproduce the old stuck journal: restore must verify absence, not unlink.
        stuck = data/'modem-feature'/'backup'/'5.json'
        stuck.write_text(json.dumps({'version':1,'original':None,'active':False,'pending':True}))
        assert mutate([5],True)[0] == 200
        assert not state()[5]['recovery_required'] and state()[5]['state']=='absent'
        assert recipes[5]['path'] not in db()
        scenario.write_text('{}')
        (data/'modem-feature'/'backup'/'8.json').unlink(missing_ok=True)  # Model a file never managed by datad.
        content = db(); content[recipes[8]['path']] = '1234'; files.write_text(json.dumps(content))
        assert mutate([8],True)[0] == 409  # Never delete unknown unmanaged data.
        assert db()[recipes[8]['path']] == '1234'
        # Exact recipe bytes do not prove datad created the file. Preserve
        # factory/third-party content when no original journal is available.
        journal1 = data/'modem-feature'/'backup'/'1.json'
        journal1.unlink(missing_ok=True)
        content = db(); content[recipes[1]['path']] = recipes[1]['hex']; files.write_text(json.dumps(content))
        before_ops = len((root/'operations.jsonl').read_text().splitlines())
        code, failed = mutate([1],True)
        assert code == 409 and failed['error']['code'] == 'modem_feature_unmanaged', failed
        assert db()[recipes[1]['path']] == recipes[1]['hex'] and not journal1.exists()
        new_ops = [json.loads(line) for line in (root/'operations.jsonl').read_text().splitlines()[before_ops:]]
        assert all(cmd == 'read' for cmd,_ in new_ops), new_ops
        # Explicit apply captures even an already-equal original. Subsequent
        # restore and repeated cycles preserve those original bytes and length.
        assert mutate([1])[0] == 200
        assert json.loads(journal1.read_text())['original'] == recipes[1]['hex']
        for _ in range(2):
            assert mutate([1],True)[0] == 200
            assert db()[recipes[1]['path']] == recipes[1]['hex']
            assert mutate([1])[0] == 200
        assert mutate([1],True)[0] == 200
        # Exact length verification catches surplus bytes, and unrelated files are untouched.
        content = db(); content['/unrelated/file'] = 'deadbeef'; files.write_text(json.dumps(content))
        scenario.write_text(json.dumps({'delay':.3}))
        with concurrent.futures.ThreadPoolExecutor() as pool:
            future = pool.submit(mutate,[5])
            time.sleep(.15)
            assert request(local,'/efs/read?path=/unrelated/file')[0] == 409
            assert future.result()[0] == 200
        scenario.write_text('{}')
        assert mutate([5],True)[0] == 200 and db()['/unrelated/file']=='deadbeef'
        for backup in (data/'modem-feature'/'backup').iterdir(): assert backup.stat().st_mode & 0o777 == 0o600
        # Two complete all-on/all-restore cycles preserve the entire fake EFS
        # file map, including an equal original, a shorter custom original,
        # absent items, a retired item, and an unrelated file.
        baseline = {'/unrelated/file':'deadbeef', recipes[1]['path']:recipes[1]['hex'],
                    recipes[2]['path']:'0102030405', recipes[8]['path']:'cafe'}
        files.write_text(json.dumps(baseline))
        for id in recipes:
            (data/'modem-feature'/'backup'/f'{id}.json').unlink(missing_ok=True)
        journal8.write_text(json.dumps({'version':1,'original':'cafe','active':False,'pending':False}))
        journal8.chmod(0o600)
        for _ in range(2):
            # Apply uses explicit supported IDs; all:true is deliberately a
            # restore-only API option, not a way to enable retired recipes.
            code, applied = mutate([1,2,3,4,5,7,10])
            assert code == 200 and {row['id'] for row in applied['results']} == {1,2,3,4,5,7,10}, applied
            assert db()[recipes[8]['path']] == 'cafe'
            for id in [1,2,3,4,5,7,10]: assert db()[recipes[id]['path']] == recipes[id]['hex']
            code, restored = request(local,'/modem-features/restore',{'all':True})
            assert code == 200 and db() == baseline, (restored,db())
        print('modem features HTTP: auth, validation, backup, repeated apply, exact readback, rollback, interrupted recovery, EFS exclusion: PASS')
    finally:
        proc.terminate()
        try: proc.wait(timeout=8)
        except subprocess.TimeoutExpired: proc.kill(); proc.wait()
        log.close()
    for model in ['u50s', 'u50pro']:
        local, lan = port(), port()
        model_data = root / model
        model_data.mkdir(mode=0o700)
        no_worker_env = dict(env)
        no_worker_env.pop('ZWRT_DATAD_EFS_TEST_WORKER')
        with open(root / (model + '.log'), 'w+') as model_log:
            proc = subprocess.Popen([BIN,'--u50-model',model,'--u50-goform-url','http://127.0.0.1:1/goform/goform_get_cmd_process','--u50-data-dir',str(model_data),'--bind','127.0.0.1','--port',str(local),'--lan-bind','127.0.0.1','--lan-port',str(lan),'--auth-token-file',str(token)], env=no_worker_env, stdout=model_log, stderr=model_log)
            try:
                for _ in range(150):
                    try:
                        code, body = request(local, '/modem-features')
                        if code == 200: break
                    except (OSError, http.client.HTTPException): pass
                    if proc.poll() is not None: model_log.seek(0); raise AssertionError(model_log.read())
                    time.sleep(.1)
                else: raise AssertionError('model test startup timeout')
                if model == 'u50s':
                    assert body['available'] is False
                    for p in (local, lan):
                        for route, payload in [('/modem-features/state',None),('/modem-features/apply',{'ids':[1]}),('/modem-features/restore',{'all':True})]:
                            code, body = request(p,route,payload)
                            assert code == 200 and body['available'] is False
                    assert not (model_data / 'modem-feature').exists()
                elif body['worker']['available'] is False:
                    for p in (local, lan):
                        assert request(p, '/modem-features/state')[0] == 503
                        assert request(p, '/modem-features/apply', {'ids':[1]})[0] == 503
                        assert request(p, '/modem-features/restore', {'all':True})[0] == 503
                    assert not (model_data / 'modem-feature').exists()
                else:
                    print('worker-not-built scenario skipped: this debug binary embeds a worker')
            finally:
                proc.terminate()
                try: proc.wait(timeout=8)
                except subprocess.TimeoutExpired: proc.kill(); proc.wait()
    print('modem feature model guard and worker availability: PASS')
