#!/usr/bin/env python3
"""Exercise only optional DevUI installation in temporary host directories."""
import hashlib
import io
import os
from pathlib import Path
import shlex
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = (ROOT / "scripts/install-u50pro.sh.in").read_text()
FUNCTION = "install_optional_devui() {" + SOURCE.split("install_optional_devui() {", 1)[1].split("\necho '[2/4]", 1)[0]


class DevuiInstallTest(unittest.TestCase):
    def run_install(self, *, ready=False, symlink=False, adb=False):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            stage = root / "stage"
            stage.mkdir()
            ui = root / "ui"
            target = root / "target"
            if symlink:
                target.mkdir(mode=0o755)
                ui.symlink_to(target)
            else:
                ui.mkdir()
                ui.chmod(0o777)
                (ui / "wallpaper.cfg").write_text("keep")
                if ready:
                    (ui / "devui.pid").write_text("123")
            bundle = root / "bundle.tar.gz"
            with tarfile.open(bundle, "w:gz") as tar:
                for name in ("zwrt-devui-u50pro", "start_u50pro.sh"):
                    data = b"#!/bin/sh\nexit 1\n"
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    tar.addfile(info, io.BytesIO(data))
            definitions = f"""
DEVUI_DIR={shlex.quote(str(ui))}
STAGE={shlex.quote(str(stage))}
BASE_URL=http://example.invalid
DEVUI_BYTES={bundle.stat().st_size}
DEVUI_SHA={hashlib.sha256(bundle.read_bytes()).hexdigest()}
download_url() {{ cp {shlex.quote(str(bundle))} "$2"; }}
sleep() {{ :; }}
pidof() {{ return 1; }}
kill() {{ [ "$1" = -0 ] && [ "$2" = 123 ]; }}
nohup() {{ echo 'fixture UI failed' >&2; }}
readlink() {{
    if [ "$1" = -f ]; then command readlink "$@";
    elif [ "$1" = /proc/123/exe ]; then printf '%s/zwrt-devui-u50pro\\n' "$DEVUI_DIR";
    else return 1; fi
}}
"""
            # The ADB payload is constructed from literal segments and a checked
            # remoteStage. Execute that same shell payload against a fixture.
            if adb:
                (stage / "zwrt-devui-u50pro.tar.gz").write_bytes(bundle.read_bytes())
                source = (ROOT / "scripts/deploy-u50pro.ps1").read_text()
                line = next(s.strip() for s in source.splitlines() if s.strip().startswith("$devuiCmd = '"))
                payload = line[len("$devuiCmd = '"):-1].replace("' + $remoteStage + '", str(stage))
                payload = payload.replace("D=/cache/zwrt-devui-u50pro-app", "D=" + shlex.quote(str(ui)))
                script = definitions + "\n" + payload
            else:
                script = definitions + "\n" + FUNCTION + "\ninstall_optional_devui\n"
            # Fixture ownership already matches the test user; record rather
            # than attempting to chown host temporary files to root.
            script = "chown() { [ \"$1\" = 0:0 ]; }\n" + script
            result = subprocess.run(["sh", "-c", script], capture_output=True, text=True, timeout=10)
            if symlink:
                self.assertEqual(target.stat().st_mode & 0o777, 0o755)
                self.assertEqual(list(target.iterdir()), [])
            else:
                self.assertEqual(ui.stat().st_mode & 0o777, 0o700)
                self.assertEqual((ui / "wallpaper.cfg").read_text(), "keep")
            return result

    @unittest.skipUnless(os.name == "posix", "Linux/WSL shell behavior")
    def test_shell_repairs_existing_directory_and_reports_failed_start(self):
        result = self.run_install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Warning: screen UI did not start", result.stderr)
        self.assertNotIn("Screen UI is running.", result.stdout)

    @unittest.skipUnless(os.name == "posix", "Linux/WSL shell behavior")
    def test_shell_verifies_running_executable(self):
        result = self.run_install(ready=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Screen UI is running.", result.stdout)

    @unittest.skipUnless(os.name == "posix", "Linux/WSL shell behavior")
    def test_shell_refuses_symlink_without_changing_target(self):
        result = self.run_install(symlink=True)
        self.assertIn("refusing symlinked", result.stderr)

    @unittest.skipUnless(os.name == "posix", "Linux/WSL shell behavior")
    def test_adb_repairs_directory_and_rejects_failed_start(self):
        result = self.run_install(adb=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("DEVUI_PID=", result.stdout)

    @unittest.skipUnless(os.name == "posix", "Linux/WSL shell behavior")
    def test_adb_success_requires_verified_pid(self):
        result = self.run_install(adb=True, ready=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("DEVUI_PID=123", result.stdout)


if __name__ == "__main__":
    unittest.main(verbosity=2)
