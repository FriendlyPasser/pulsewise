package stats

import (
	"fmt"
	"sync"
	"testing"
	"time"
)

func fakeIO() *diskTracker {
	d := newDiskTracker()
	d.identity = func(pid int) rawProcess {
		if pid == 10 {
			return rawProcess{pid: pid, path: "/Applications/Editor.app/Contents/MacOS/editor"}
		}
		return rawProcess{pid: pid, ppid: 10, name: fmt.Sprintf("helper%d", pid)}
	}
	return d
}

func TestIOProcessLifetime(t *testing.T) {
	d := fakeIO()
	const start = time.Hour
	rows := []ioCounter{{11, 2, ioBytes{1, 100}}, {10, 1, ioBytes{100, 500}}}
	d.record(start, 10, rows)
	if a := d.detail(time.Minute, start); len(a.Apps) != 0 || len(a.History) != 0 {
		t.Fatal(a)
	}
	rows[0].bytes = ioBytes{51, 200}
	rows[1].bytes = ioBytes{50, 550} // read counter went backwards
	d.record(start+5*time.Second, 20, rows)
	a := d.detail(time.Minute, start+5*time.Second)
	if len(a.Apps) != 1 || a.Apps[0].Name != "Editor" || len(a.Apps[0].Processes) != 2 ||
		a.Apps[0].Write != 150 || a.Apps[0].Read != 50 || a.Apps[0].WriteRate != 30 ||
		len(a.History) != 1 || a.History[0].Read != 10 {
		t.Fatal(a)
	}
	// A process born during the interval reuses the helper's PID. Keep
	// the old helper's history but do not subtract its lifetime counters.
	rows[0] = ioCounter{11, 21, ioBytes{0, 250}}
	d.record(start+6*time.Second, 30, rows)
	a = d.detail(time.Minute, start+6*time.Second)
	if len(a.Apps) != 1 || len(a.Apps[0].Processes) != 3 || a.Apps[0].Write != 400 || a.Apps[0].WriteRate != 250 {
		t.Fatal(a)
	}
	d.record(start+7*time.Second, 40, rows[1:])
	if len(d.live) != 1 || len(d.links) != 1 {
		t.Fatal("retained dead process")
	}
	if a = d.detail(time.Minute, start+7*time.Second); a.Apps[0].Write != 400 || a.Apps[0].WriteRate != 0 {
		t.Fatal(a)
	}
	d.record(start+8*time.Second, 50, nil)
	rows[1].bytes.write += 1 << 30
	d.record(start+9*time.Second, 60, rows)
	rows[1].bytes.write += 1 << 30
	d.record(start+30*time.Second, 70, rows)
	if a = d.detail(time.Minute, start+30*time.Second); a.Apps[0].Write != 400 || len(a.History) != 0 {
		t.Fatal(a)
	}
	d.record(start+time.Hour*25, 80, rows)
	if a = d.detail(24*time.Hour, start+time.Hour*25); len(a.Apps) != 0 {
		t.Fatal(a)
	}
}

func TestIOHistoryWindows(t *testing.T) {
	d := fakeIO()
	rows := []ioCounter{{10, 1, ioBytes{}}}
	const start = time.Hour
	// Fill and wrap all rings. Long windows have minute / five-minute
	// resolution; these samples end on the final second of a bucket.
	for i := 0; i <= 90000; i++ {
		rows[0].bytes.write = uint64(i)
		d.record(start+time.Duration(i)*time.Second-time.Second, uint64(i+1), rows)
	}
	for _, w := range []time.Duration{time.Minute, 5 * time.Minute, time.Hour, 24 * time.Hour} {
		a := d.detail(w, d.last)
		if len(a.Apps) != 1 || a.Apps[0].Write != uint64(w.Seconds()) || a.Seconds != int64(w.Seconds()) ||
			len(a.History) != 65 || a.History[0].Write != 1 || a.History[64].Age != 64 {
			t.Fatalf("%s: %+v", w, a)
		}
	}
}

func TestIOBucketBound(t *testing.T) {
	b := newIORing(2, 0)
	for i := range 2 * maxBucketProcesses {
		b.add(&ioOwner{pid: i}, ioBytes{1, 2})
	}
	if len(b.active) != maxBucketProcesses+1 || b.buckets[b.head].total.read != 2*maxBucketProcesses || b.active[nil].write != 2*maxBucketProcesses {
		t.Fatal(b.buckets[b.head].total, len(b.active))
	}
}

func TestIOPollFrequency(t *testing.T) {
	d := fakeIO()
	n := 0
	d.read = func() ([]ioCounter, uint64) { n++; return []ioCounter{{10, 1, ioBytes{}}}, uint64(n) }
	for i := 1; i <= 11; i++ {
		d.tick(time.Duration(i) * time.Second)
	}
	if n != 3 {
		t.Fatalf("background polls %d", n)
	}
	d.detail(time.Minute, 11*time.Second)
	for i := 12; i <= 18; i++ {
		d.tick(time.Duration(i) * time.Second)
	}
	if n != 6 {
		t.Fatalf("expected two fast samples then background at 18s, got %d", n)
	}
}

func TestConcurrentDiskActivity(t *testing.T) {
	d := fakeIO()
	d.read = func() ([]ioCounter, uint64) { return []ioCounter{{10, 1, ioBytes{}}}, 1 }
	var wg sync.WaitGroup
	for range 2 {
		wg.Go(func() {
			for i := range 100 {
				d.detail(time.Minute, time.Duration(i)*time.Second)
			}
		})
	}
	for i := range 100 {
		d.tick(time.Duration(i+1) * time.Second)
	}
	wg.Wait()
}

func TestIOCoarseBucketOverflowPreservesRate(t *testing.T) {
	d := fakeIO()
	rows := make([]ioCounter, maxBucketProcesses)
	for i := range rows {
		rows[i] = ioCounter{pid: 10 + i, start: 1}
	}
	d.record(time.Hour, 1, rows)
	for i := range rows {
		rows[i].bytes.write = 1
	}
	d.record(time.Hour+time.Second, 2, rows)
	rows = append(rows, ioCounter{pid: 999, start: 3, bytes: ioBytes{write: 4096}})
	d.record(time.Hour+2*time.Second, 4, rows)
	for _, w := range []time.Duration{time.Hour, 24 * time.Hour, time.Minute} {
		a := d.detail(w, d.last)
		var total uint64
		var rate float64
		for _, app := range a.Apps {
			total += app.Write
			rate += app.WriteRate
		}
		if total != maxBucketProcesses+4096 || rate != 4096 {
			t.Fatalf("%s: total=%d, rate=%v", w, total, rate)
		}
	}
}

func TestOverviewDiskRates(t *testing.T) {
	d := fakeIO()
	s := &Sampler{io: d}
	counter := ioCounter{pid: 10, start: 1}
	polls := 0
	d.read = func() ([]ioCounter, uint64) {
		polls++
		counter.bytes.write += 5000
		return []ioCounter{counter}, uint64(polls)
	}
	at := time.Duration(continuousNow())
	for i := range 35 {
		d.tick(at - time.Duration(34-i)*time.Second)
	}
	got := s.DiskRates()
	if polls != 7 || len(got) != 5 || got[0].Age != 4 || got[0].Write != 1000 || got[4].Age != 24 {
		t.Fatalf("background polls=%d chart=%+v", polls, got)
	}
	got[0].Write = 0
	if s.DiskRates()[0].Write != 1000 || polls != 7 {
		t.Fatal("overview must read a copy without polling")
	}
	d.tick(at + time.Second)
	d.tick(at + 2*time.Second)
	got = s.DiskRates()
	if polls != 9 || got[0].Age != 0 || got[0].Write != 5000 || got[1].Age != 1 || got[2].Age != 6 {
		t.Fatalf("foreground polls=%d chart=%+v", polls, got)
	}
	d.tick(at + 20*time.Second)
	if len(s.DiskRates()) != 0 {
		t.Fatal("must not connect a trace across sleep")
	}
}

func TestIORankingTracksNewSamples(t *testing.T) {
	for _, w := range []time.Duration{time.Hour, 24 * time.Hour} {
		d := fakeIO()
		start := time.Hour
		rows := []ioCounter{{10, 1, ioBytes{}}}
		d.record(start, 1, rows)
		instances := 1
		for i := 1; i <= 305; i++ {
			if i == 3 { // The old instance stays in the history.
				instances++
				rows[0] = ioCounter{pid: 10, start: 4}
			}
			rows[0].bytes.write += uint64(i)
			d.record(start+time.Duration(i)*time.Second, uint64(i+1), rows)
			a := d.detail(w, d.last)
			if len(a.Apps) != 1 {
				t.Fatal(a.Apps)
			}
			app := a.Apps[0]
			if app.Write != uint64(i*(i+1)/2) || app.WriteRate != float64(i) || len(app.Processes) != instances {
				t.Fatalf("window %v sample %d: %+v", w, i, app)
			}
			var total uint64
			for _, p := range app.Processes {
				total += p.Write
			}
			if total != app.Write {
				t.Fatalf("process sum %d, app %+v", total, app)
			}
			a.Apps[0].Write = 0
			app.Processes[0].Write = 0
		}
		d.record(d.last+w, 400, rows)
		if got := d.detail(w, d.last); len(got.Apps) != 0 {
			t.Fatal("expired history", got.Apps)
		}
	}
}
