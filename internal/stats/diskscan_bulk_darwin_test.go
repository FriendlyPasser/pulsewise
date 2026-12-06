package stats

import (
	"context"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestBulkDiskScanMatchesLegacy(t *testing.T) {
	root := t.TempDir()
	for _, name := range []string{
		"z/tie", "a/tie", "z/app.app/Contents/data", "Unicode-e\u0301", strings.Repeat("n", 240),
	} {
		writeRealFile(t, filepath.Join(root, name), 32*1024)
	}
	for _, pair := range []struct {
		old, new string
		link     func(string, string) error
	}{
		{"z/tie", "a/linked", os.Link},
		{"z", "symlink", os.Symlink},
		{"z/tie", "file-symlink", os.Symlink},
	} {
		if err := pair.link(filepath.Join(root, pair.old), filepath.Join(root, pair.new)); err != nil {
			t.Fatal(err)
		}
	}
	writeRealFile(t, filepath.Join(root, "empty"), 0)
	writeRealFile(t, filepath.Join(root, "sparse"), 4096)
	if err := os.Truncate(filepath.Join(root, "sparse"), 1024*1024); err != nil {
		t.Fatal(err)
	}
	if err := syscall.Mkfifo(filepath.Join(root, "pipe"), 0o600); err != nil {
		t.Fatal(err)
	}
	if os.Geteuid() != 0 {
		for _, name := range []string{"locked-a", "locked-z"} {
			dir := filepath.Join(root, name)
			writeRealFile(t, filepath.Join(dir, "hidden"), 4096)
			if err := os.Chmod(dir, 0); err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { _ = os.Chmod(dir, 0o700) })
		}
	}

	ctx := context.Background()
	read := newScanDirReader(root)
	dir, err := read(ctx, root)
	if err != nil {
		t.Fatal(err)
	}
	if isAPFS(root) {
		info, err := os.Lstat(filepath.Join(root, "sparse"))
		if err != nil {
			t.Fatal(err)
		}
		stat, ok := statRegularFile(info)
		if !ok {
			t.Fatal("sparse file has no stat metadata")
		}
		found := false
		for _, entry := range dir.bulk {
			if entry.name == "sparse" && entry.singleLink && entry.allocated == stat.Allocated && entry.logical == stat.Logical {
				found = true
			}
		}
		if !found {
			t.Fatalf("bulk reader did not return expected sparse metadata: %+v", dir.bulk)
		}
	}

	scan := func(limit int, reader func(context.Context, string) (scanDirectory, error)) DiskScanStatus {
		scanner := newDiskScanner(ctx, limit, root)
		scanner.status = DiskScanStatus{ID: 1, Root: root, State: DiskScanScanning, Limit: limit}
		scanner.startedTime = time.Now()
		runCtx, cancel := context.WithCancel(ctx)
		scanner.runScanWithReader(runCtx, cancel, 1, root, reader)
		status := scanner.Status()
		status.ElapsedMs = 0
		status.FinishedAt = 0
		if status.State != DiskScanCompleted {
			t.Fatalf("scan did not complete: %+v", status)
		}
		return status
	}
	for _, limit := range []int{3, 100} {
		got, want := scan(limit, read), scan(limit, readLegacyScanDirectory)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("limit %d: bulk scan = %+v\nlegacy scan = %+v", limit, got, want)
		}
	}
}
