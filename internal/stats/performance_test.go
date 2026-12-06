package stats

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func BenchmarkDiskScan(b *testing.B) {
	for _, shape := range []struct {
		name   string
		dirs   int
		perDir int
		nest   bool
	}{
		{"Wide", 1, 10000, false},
		{"Nested", 128, 80, true},
	} {
		b.Run(shape.name, func(b *testing.B) {
			root := b.TempDir()
			dirs := []string{root}
			for i := range shape.dirs {
				dir := root
				if shape.nest {
					dir = filepath.Join(dirs[i/4], fmt.Sprintf("d%03d", i))
					if err := os.Mkdir(dir, 0o755); err != nil {
						b.Fatal(err)
					}
					dirs = append(dirs, dir)
				}
				data := make([]byte, 4096)
				for j := range shape.perDir {
					if err := os.WriteFile(filepath.Join(dir, fmt.Sprintf("f%05d", j)), data, 0o644); err != nil {
						b.Fatal(err)
					}
				}
			}
			ctx := context.Background()
			scanner := NewDiskScanner(ctx)
			b.ReportAllocs()
			for b.Loop() {
				scanner.status = DiskScanStatus{ID: 1, Root: root, State: DiskScanScanning}
				scanner.startedTime = time.Now()
				ctx, cancel := context.WithCancel(ctx)
				scanner.runScan(ctx, cancel, 1, root)
				if scanner.status.State != DiskScanCompleted || scanner.status.ScannedFiles != shape.dirs*shape.perDir {
					b.Fatalf("scan did not complete: %+v", scanner.status)
				}
			}
		})
	}
}

func BenchmarkMemoryDetail(b *testing.B) {
	sampler := NewSampler(time.Second)
	sampler.sample()
	b.ReportAllocs()
	for b.Loop() {
		sampler.MemoryDetail()
	}
}
