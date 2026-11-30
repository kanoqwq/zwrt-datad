package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"syscall"
	"time"
)

const installDir = "/cache/zwrt-datad"
const devuiInstallDir = "/cache/zwrt-devui-u50pro-app"

type outcome struct {
	Success bool
	Message string
}

func main() {
	base := flag.String("base-url", release.BaseURL, "HTTPS directory containing zwrt-datad-armv7")
	local := flag.String("file", "", "use a local datad binary (offline installation)")
	devuiLocal := flag.String("devui-file", "", "use a local zwrt-devui-u50pro.tar.gz bundle (offline installation)")
	skipDevui := flag.Bool("skip-devui", false, "skip installing the optional U50 Pro screen UI bundle")
	preflight := flag.Bool("preflight", false, "check device without installing")
	verify := flag.String("verify-download", "", "download and verify to a NEW path, without installing")
	worker := flag.String("worker", "", "internal detached deployment worker")
	flag.Parse()
	var err error
	switch {
	case *worker != "":
		err = runWorker(*worker)
	case *verify != "":
		err = obtain(*base, *local, *verify)
	default:
		err = install(*base, *local, *devuiLocal, *skipDevui, *preflight)
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "ERROR:", err)
		os.Exit(1)
	}
}

func runCommand(timeout time.Duration, name string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, name, args...)
	cmd.WaitDelay = 2 * time.Second
	b, err := cmd.CombinedOutput()
	if ctx.Err() != nil {
		return string(b), fmt.Errorf("%s timed out", name)
	}
	return string(b), err
}

func preflight() error {
	if os.Geteuid() != 0 {
		return fmt.Errorf("root ADB/shell is required")
	}
	if runtime.GOARCH != "arm" {
		return fmt.Errorf("installer requires ARMv7 Linux")
	}
	model, err := runCommand(5*time.Second, "cfg", "get", "model_name")
	if err != nil || strings.TrimSpace(model) != "MU5120" {
		return fmt.Errorf("device is not verified as U50 Pro / MU5120")
	}
	arch, err := runCommand(5*time.Second, "uname", "-m")
	if err != nil || strings.TrimSpace(arch) != "armv7l" {
		return fmt.Errorf("expected armv7l, got %q", arch)
	}
	for _, name := range []string{"sh", "sha256sum", "timeout", "awk", "grep", "readlink", "cp", "mv", "chmod", "mkdir", "rmdir", "rm", "ln", "cmp", "cat", "dirname", "mount", "sync", "sleep", "systemctl"} {
		if _, err := exec.LookPath(name); err != nil {
			return fmt.Errorf("required device utility is missing: %s", name)
		}
	}
	if info, err := os.Lstat(installDir); err == nil {
		if !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
			return fmt.Errorf("unsafe installation directory")
		}
	} else if !os.IsNotExist(err) {
		return err
	}
	if _, err := os.Lstat(installDir + "/.deploy-lock"); !os.IsNotExist(err) {
		return fmt.Errorf("deployment lock exists; inspect its PID/result before retrying")
	}
	var stat syscall.Statfs_t
	if err := syscall.Statfs("/cache", &stat); err != nil {
		return err
	}
	if stat.Bavail*uint64(stat.Bsize) < uint64(release.Bytes*3+(4<<20)) {
		return fmt.Errorf("insufficient free space on /cache")
	}
	return nil
}

func install(base, local, devuiLocal string, skipDevui, checkOnly bool) error {
	fmt.Printf("U50 Pro installer r4 / datad %s\n[1/5] Checking device...\n", release.Version)
	if err := preflight(); err != nil {
		return err
	}
	if checkOnly {
		fmt.Println("Preflight OK (no files changed)")
		return nil
	}
	if err := os.MkdirAll(installDir, 0700); err != nil {
		return err
	}
	stage, err := os.MkdirTemp(installDir, ".deploy.")
	if err != nil {
		return err
	}
	fmt.Println("Work directory:", stage)
	fmt.Println("[2/5] Obtaining and verifying binary...")
	binary := filepath.Join(stage, "zwrt-datad")
	if err = obtain(base, local, binary); err != nil {
		return err
	}
	if err = os.Chmod(binary, 0700); err != nil {
		return err
	}
	version, err := runCommand(10*time.Second, binary, "--version")
	if err != nil || strings.TrimSpace(version) != "zwrt-datad "+release.Version {
		return fmt.Errorf("binary version check failed: %q (%v)", version, err)
	}
	fmt.Println("[3/5] Preparing checked deployment files...")
	if err = prepareStage(stage); err != nil {
		return err
	}
	self, err := os.Executable()
	if err != nil {
		return err
	}
	cmd, err := startDetached(self, stage)
	if err != nil {
		return err
	}
	fmt.Printf("[4/5] Installing; worker PID %d (survives ADB disconnect)...\n", cmd.Process.Pid)
	fmt.Println("Log:", filepath.Join(stage, "worker.log"))
	if err = followWorker(cmd, stage); err != nil {
		return err
	}
	if !skipDevui && release.DevuiSHA256 != "" && release.DevuiBytes > 0 {
		// In offline mode (`--file`) without `--devui-file` and no base URL, skip download silently.
		if devuiLocal != "" || (local == "" && base != "") {
			installOptionalDevui(base, devuiLocal, stage)
		}
	}
	return nil
}

func localDatadControl(action string) bool {
	body := fmt.Sprintf(`{"action":%q,"params":{}}`, action)
	client := &http.Client{Timeout: 20 * time.Second}
	resp, err := client.Post("http://127.0.0.1:9460/control", "application/json", bytes.NewBufferString(body))
	if err != nil {
		return false
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return false
	}
	var parsed struct {
		OK bool `json:"ok"`
	}
	if json.NewDecoder(io.LimitReader(resp.Body, 64*1024)).Decode(&parsed) != nil {
		return false
	}
	return parsed.OK
}

func copyAtomicFile(src, dst string, mode os.FileMode) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	tmp := dst + ".new"
	_ = os.Remove(tmp)
	out, err := os.OpenFile(tmp, os.O_CREATE|os.O_EXCL|os.O_WRONLY, mode)
	if err != nil {
		return err
	}
	if _, err = io.Copy(out, in); err != nil {
		out.Close()
		_ = os.Remove(tmp)
		return err
	}
	if err = out.Sync(); err != nil {
		out.Close()
		_ = os.Remove(tmp)
		return err
	}
	if err = out.Close(); err != nil {
		_ = os.Remove(tmp)
		return err
	}
	if err = os.Chmod(tmp, mode); err != nil {
		_ = os.Remove(tmp)
		return err
	}
	return os.Rename(tmp, dst)
}

// MkdirAll does not repair an existing directory's owner or mode. DevUI refuses
// directories writable by other users; normalize this directory, never /cache.
func prepareDevuiDirectory(dir string) error {
	if err := os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	fd, err := syscall.Open(dir, syscall.O_RDONLY|syscall.O_DIRECTORY|syscall.O_NOFOLLOW|syscall.O_CLOEXEC, 0)
	if err != nil {
		return err
	}
	f := os.NewFile(uintptr(fd), dir)
	defer f.Close()
	if err := f.Chown(os.Geteuid(), os.Getegid()); err != nil {
		return err
	}
	return f.Chmod(0700)
}

func devuiProcessRunning(root, proc string) bool {
	data, err := os.ReadFile(filepath.Join(root, "devui.pid"))
	if err != nil {
		return false
	}
	pid, err := strconv.Atoi(strings.TrimSpace(string(data)))
	if err != nil || pid <= 1 {
		return false
	}
	// The launcher shell contains the UI directory in argv, but is not the UI.
	exe, err := os.Readlink(filepath.Join(proc, strconv.Itoa(pid), "exe"))
	return err == nil && exe == filepath.Join(root, "zwrt-devui-u50pro")
}

func waitForDevui(root string, duration time.Duration) bool {
	deadline := time.Now().Add(duration)
	var since time.Time
	for time.Now().Before(deadline) {
		if devuiProcessRunning(root, "/proc") {
			if since.IsZero() {
				since = time.Now()
			} else if time.Since(since) >= time.Second {
				return true
			}
		} else {
			since = time.Time{}
		}
		time.Sleep(125 * time.Millisecond)
	}
	return false
}

func installOptionalDevui(base, devuiLocal, stage string) {
	fmt.Println("[DevUI] Obtaining optional U50 Pro screen UI bundle...")
	bundlePath := filepath.Join(stage, "devui.tar.gz")
	extractDir := filepath.Join(stage, "devui")
	defer func() {
		_ = os.RemoveAll(extractDir)
		_ = os.Remove(bundlePath)
	}()
	if err := obtainDevui(base, devuiLocal, bundlePath); err != nil {
		fmt.Fprintf(os.Stderr, "[DevUI] Warning: %v; datad remains active.\n", err)
		return
	}
	if info, err := os.Lstat(devuiInstallDir); err == nil {
		if !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
			fmt.Fprintln(os.Stderr, "[DevUI] Warning: refusing symlinked DevUI directory; datad remains active.")
			return
		}
	} else if !os.IsNotExist(err) {
		fmt.Fprintf(os.Stderr, "[DevUI] Warning: cannot inspect DevUI directory: %v\n", err)
		return
	}
	if err := prepareDevuiDirectory(devuiInstallDir); err != nil {
		fmt.Fprintf(os.Stderr, "[DevUI] Warning: cannot secure DevUI directory: %v; datad remains active.\n", err)
		return
	}
	if err := os.MkdirAll(extractDir, 0700); err != nil {
		fmt.Fprintf(os.Stderr, "[DevUI] Warning: cannot create extract directory: %v\n", err)
		return
	}
	if out, err := runCommand(60*time.Second, "tar", "-xzf", bundlePath, "-C", extractDir); err != nil {
		fmt.Fprintf(os.Stderr, "[DevUI] Warning: failed to extract bundle: %v (%s)\n", err, strings.TrimSpace(out))
		return
	}
	manifest := filepath.Join(extractDir, "DEVUI-SHA256SUMS")
	if _, err := os.Stat(manifest); err == nil {
		cmd := exec.Command("sha256sum", "-c", "DEVUI-SHA256SUMS")
		cmd.Dir = extractDir
		if out, err := cmd.CombinedOutput(); err != nil {
			fmt.Fprintf(os.Stderr, "[DevUI] Warning: inner manifest check failed: %v (%s)\n", err, strings.TrimSpace(string(out)))
			return
		}
	}
	if !localDatadControl("devui.stop") {
		_, _ = runCommand(5*time.Second, "sh", "-c", "for p in $(pidof zwrt-devui-u50pro 2>/dev/null || true); do kill -TERM \"$p\" 2>/dev/null || true; done; sleep 2")
	}
	allowed := []struct {
		name string
		mode os.FileMode
	}{
		{"zwrt-devui-u50pro", 0755},
		{"start_u50pro.sh", 0755},
		{"NotoSansSC.ttf", 0644},
		{"NotoSansSC-OFL.txt", 0644},
		{"eosd-assets.bin", 0644},
		{"DEVUI-SHA256SUMS", 0644},
	}
	for _, item := range allowed {
		src := filepath.Join(extractDir, item.name)
		if info, err := os.Lstat(src); err == nil && info.Mode().IsRegular() {
			if err := copyAtomicFile(src, filepath.Join(devuiInstallDir, item.name), item.mode); err != nil {
				fmt.Fprintf(os.Stderr, "[DevUI] Warning: failed to install %s: %v\n", item.name, err)
				return
			}
		}
	}
	autostart := filepath.Join(devuiInstallDir, "autostart")
	if _, err := os.Lstat(autostart); os.IsNotExist(err) {
		_ = os.WriteFile(autostart, []byte("1\n"), 0644)
	}
	fmt.Println("[DevUI] Installed to /cache/zwrt-devui-u50pro-app; launching screen UI...")
	if !localDatadControl("devui.start") {
		_, _ = runCommand(10*time.Second, "sh", "-c", "nohup setsid sh /cache/zwrt-devui-u50pro-app/start_u50pro.sh --seconds 0 --allow-controls </dev/null >/dev/null 2>/cache/zwrt-devui-u50pro-app/devui.log &")
	}
	if waitForDevui(devuiInstallDir, 5*time.Second) {
		fmt.Println("[DevUI] Screen UI is running.")
		return
	}
	fmt.Fprintln(os.Stderr, "[DevUI] Warning: screen UI did not stay running; datad remains active. Log: /cache/zwrt-devui-u50pro-app/devui.log")
	if data, err := os.ReadFile(filepath.Join(devuiInstallDir, "devui.log")); err == nil {
		if len(data) > 4096 {
			data = data[len(data)-4096:]
		}
		fmt.Fprintln(os.Stderr, strings.TrimSpace(string(data)))
	}
}

func prepareStage(stage string) error {
	files := map[string][]byte{"service-control.sh": serviceScript, "deploy-transaction.sh": transactionScript, "start.sh": startScript, "zwrt-datad.service": unitFile}
	for name, data := range files {
		if len(data) == 0 {
			return fmt.Errorf("installer was built without embedded %s", name)
		}
		if err := os.WriteFile(filepath.Join(stage, name), data, 0700); err != nil {
			return err
		}
	}
	var manifest strings.Builder
	for _, name := range []string{"zwrt-datad", "service-control.sh", "deploy-transaction.sh", "start.sh", "zwrt-datad.service"} {
		f, err := os.Open(filepath.Join(stage, name))
		if err != nil {
			return err
		}
		hash := sha256.New()
		_, err = io.Copy(hash, f)
		f.Close()
		if err != nil {
			return err
		}
		fmt.Fprintf(&manifest, "%x  %s\n", hash.Sum(nil), name)
	}
	return os.WriteFile(filepath.Join(stage, "SHA256SUMS"), []byte(manifest.String()), 0600)
}

func startDetached(self, stage string) (*exec.Cmd, error) {
	log, err := os.OpenFile(filepath.Join(stage, "worker.log"), os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return nil, err
	}
	defer log.Close()
	input, err := os.Open(os.DevNull)
	if err != nil {
		return nil, err
	}
	defer input.Close()
	cmd := exec.Command(self, "--worker", stage)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	cmd.Stdin = input
	cmd.Stdout = log
	cmd.Stderr = log
	if err = cmd.Start(); err != nil {
		return nil, err
	}
	return cmd, nil
}

func runWorker(stage string) error {
	if os.Geteuid() != 0 || filepath.Dir(stage) != installDir || !strings.HasPrefix(filepath.Base(stage), ".deploy.") {
		return fmt.Errorf("invalid worker context")
	}
	real, err := filepath.EvalSymlinks(stage)
	if err != nil || real != stage {
		return fmt.Errorf("unsafe staging path")
	}
	syscall.Umask(0077)
	signal.Ignore(syscall.SIGHUP)
	return executeTransaction(stage, 3*time.Minute)
}

func executeTransaction(stage string, deadline time.Duration) error {
	if err := os.WriteFile(filepath.Join(stage, "worker.pid"), []byte(strconv.Itoa(os.Getpid())+"\n"), 0600); err != nil {
		return err
	}
	fmt.Println("Deployment worker started; running transaction.")
	cmd := exec.Command("sh", filepath.Join(stage, "deploy-transaction.sh"), stage)
	cmd.Stdout = os.Stdout
	cmd.Stderr = os.Stderr
	err := cmd.Start()
	if err == nil {
		finished := make(chan error, 1)
		go func() { finished <- cmd.Wait() }()
		timer := time.NewTimer(deadline)
		defer timer.Stop()
		select {
		case err = <-finished:
		case <-timer.C:
			fmt.Println("Deployment deadline reached; requesting rollback. Waiting for recovery result...")
			_ = cmd.Process.Signal(syscall.SIGTERM)
			err = <-finished
			if err == nil {
				err = fmt.Errorf("deployment exceeded deadline")
			}
		}
	}
	return saveOutcome(stage, err)
}

func saveOutcome(stage string, processErr error) error {
	b, readErr := os.ReadFile(filepath.Join(stage, "result"))
	message := strings.TrimSpace(string(b))
	success := processErr == nil && readErr == nil && strings.HasPrefix(message, "SUCCESS:")
	if message == "" {
		message = fmt.Sprintf("transaction did not produce a verified result (process: %v; result: %v)", processErr, readErr)
	}
	if processErr != nil {
		message += fmt.Sprintf("; process: %v", processErr)
	}
	data, _ := json.Marshal(outcome{success, message})
	tmp := filepath.Join(stage, "worker-result.json.tmp")
	if err := os.WriteFile(tmp, data, 0600); err != nil {
		return err
	}
	if err := os.Rename(tmp, filepath.Join(stage, "worker-result.json")); err != nil {
		return err
	}
	if !success {
		return fmt.Errorf("%s", message)
	}
	return nil
}

func followWorker(cmd *exec.Cmd, stage string) error {
	finished := make(chan error, 1)
	go func() { finished <- cmd.Wait() }()
	ticker := time.NewTicker(time.Second)
	defer ticker.Stop()
	var offset int64
	flush := func() {
		f, err := os.Open(filepath.Join(stage, "worker.log"))
		if err != nil {
			return
		}
		defer f.Close()
		if _, err = f.Seek(offset, io.SeekStart); err == nil {
			n, _ := io.Copy(os.Stdout, f)
			offset += n
		}
	}
	started := time.Now()
	ticks := 0
	for {
		select {
		case err := <-finished:
			flush()
			data, readErr := os.ReadFile(filepath.Join(stage, "worker-result.json"))
			var result outcome
			if readErr != nil || json.Unmarshal(data, &result) != nil {
				return fmt.Errorf("worker exited without verified result (%v); inspect %s/worker.log", err, stage)
			}
			if err != nil || !result.Success {
				return fmt.Errorf("%s; logs/backups: %s", result.Message, stage)
			}
			fmt.Println("[5/5]", result.Message)
			if strings.HasPrefix(result.Message, "SUCCESS: session;") {
				fmt.Println("Session only: after reboot run sh /cache/zwrt-datad/start.sh")
			}
			fmt.Println("App: ZWRT mode, device LAN IP, port 9461, admin + original web password.")
			return nil
		case <-ticker.C:
			flush()
			ticks++
			if ticks%10 == 0 {
				fmt.Printf("Worker %d running (%ds); transaction output shown above.\n", cmd.Process.Pid, int(time.Since(started).Seconds()))
			}
		}
	}
}
