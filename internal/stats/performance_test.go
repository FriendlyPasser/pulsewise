package stats

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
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

// BenchmarkDiskActivityPoll includes macOS process enumeration, rusage,
// identity cache maintenance, and all three levels of history.
func BenchmarkDiskActivityPoll(b *testing.B) {
	t := newDiskTracker()
	now := time.Duration(continuousNow())
	t.tick(now)
	if len(t.live) == 0 {
		b.Fatal("no process counters")
	}
	b.ReportAllocs()
	for b.Loop() {
		now += 5 * time.Second
		t.tick(now)
	}
	b.ReportMetric(float64(len(t.live)), "processes")
}

// Simulate a full day of 5s polls: 400 processes, eight writers per
// interval rotating through 80 PIDs, one process replaced per minute.
// Report retained heap separately from the cost of a foreground query.
func BenchmarkDiskActivityDay(b *testing.B) {
	benchmarkDay(b, false)
}

// Include incoming foreground samples and bucket rollovers, so a benchmark
// on unchanged history cannot hide the cost of maintaining the ranking.
func BenchmarkDiskActivityLiveDay(b *testing.B) {
	benchmarkDay(b, true)
}

func benchmarkDay(b *testing.B, live bool) {
	var before, after runtime.MemStats
	runtime.GC()
	runtime.ReadMemStats(&before)
	t := fakeIO()
	rows := make([]ioCounter, 400)
	for i := range rows {
		rows[i] = ioCounter{pid: 10 + i, start: 1}
	}
	for i := 0; i <= 24*60*12; i++ {
		if i%12 == 0 {
			idx := 1 + i/12%79
			rows[idx].start = uint64(i + 1)
			rows[idx].bytes = ioBytes{}
		}
		for j := range 8 {
			rows[(8*i+j)%80].bytes.write += 4096
		}
		t.record(time.Hour+time.Duration(i)*5*time.Second, uint64(i+1), rows)
	}
	if live {
		t.detail(24*time.Hour, t.last)
	}
	runtime.GC()
	runtime.ReadMemStats(&after)
	b.ReportAllocs()
	for b.Loop() {
		if live {
			sec := int(t.last / time.Second)
			if sec%60 == 0 {
				idx := 1 + sec/60%79
				rows[idx].start = t.lastMach + 1
				rows[idx].bytes = ioBytes{}
			}
			for j := range 8 {
				rows[(sec*8+j)%80].bytes.write += 4096
			}
			t.record(t.last+time.Second, t.lastMach+1, rows)
		}
		t.detail(24*time.Hour, t.last)
	}
	b.ReportMetric(float64(int64(after.HeapAlloc)-int64(before.HeapAlloc))/1024, "KiB-retained")
}
