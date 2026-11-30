package main

import (
	"os"
	"path/filepath"
	"testing"
)

func TestPrepareDevuiDirectoryRepairsExistingPermissions(t *testing.T) {
	root := t.TempDir()
	for _, name := range []string{"new", "existing"} {
		dir := filepath.Join(root, name)
		if name == "existing" {
			if err := os.Mkdir(dir, 0700); err != nil {
				t.Fatal(err)
			}
			if err := os.Chmod(dir, 0777); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(filepath.Join(dir, "wallpaper.cfg"), []byte("keep"), 0600); err != nil {
				t.Fatal(err)
			}
		}
		if err := prepareDevuiDirectory(dir); err != nil {
			t.Fatal(err)
		}
		info, err := os.Stat(dir)
		if err != nil || info.Mode().Perm() != 0700 {
			t.Fatalf("directory not private: %v %v", info, err)
		}
		if name == "existing" {
			if data, err := os.ReadFile(filepath.Join(dir, "wallpaper.cfg")); err != nil || string(data) != "keep" {
				t.Fatal("existing user configuration changed", err)
			}
		}
	}
}

func TestPrepareDevuiDirectoryRejectsSymlink(t *testing.T) {
	root := t.TempDir()
	target := filepath.Join(root, "target")
	if err := os.Mkdir(target, 0755); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(root, "link")
	if err := os.Symlink(target, link); err != nil {
		t.Fatal(err)
	}
	if err := prepareDevuiDirectory(link); err == nil {
		t.Fatal("accepted a symlink")
	}
	info, _ := os.Stat(target)
	if info.Mode().Perm() != 0755 {
		t.Fatal("changed symlink target permissions")
	}
}

func TestDevuiRunningRequiresActualExecutable(t *testing.T) {
	root := t.TempDir()
	proc := t.TempDir()
	pidDir := filepath.Join(proc, "123")
	if err := os.Mkdir(pidDir, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "devui.pid"), []byte("123\n"), 0600); err != nil {
		t.Fatal(err)
	}
	exe := filepath.Join(pidDir, "exe")
	for _, target := range []string{"/bin/sh", filepath.Join(root, "start_u50pro.sh"), filepath.Join(root, "zwrt-devui-u50pro")} {
		_ = os.Remove(exe)
		if err := os.Symlink(target, exe); err != nil {
			t.Fatal(err)
		}
		want := target == filepath.Join(root, "zwrt-devui-u50pro")
		if devuiProcessRunning(root, proc) != want {
			t.Fatalf("wrong process identification: %s", target)
		}
	}
	_ = os.WriteFile(filepath.Join(root, "devui.pid"), []byte("0\n"), 0600)
	if devuiProcessRunning(root, proc) {
		t.Fatal("accepted PID 0")
	}
}
