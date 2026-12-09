package stats

import (
	"context"
	"reflect"
	"sync"
	"testing"
	"time"
)

func countingSampler(interval time.Duration) *Sampler {
	n := 0.0
	return newSampler(interval, func() Snapshot {
		n++
		return Snapshot{
			CPU: CPU{Usage: n}, GPU: GPU{Usage: -1},
			Memory:  Memory{Total: 1024, App: uint64(n), Wired: 2, Compressed: 3},
			Network: Network{Down: n * 10, Up: n * 5},
		}
	})
}

func TestCPUUsesCounterDifferences(t *testing.T) {
	cpu := cpuBetween(ticks{100, 200, 300}, ticks{120, 210, 370})
	if cpu.User != 20 || cpu.System != 10 || cpu.Idle != 70 || cpu.Usage != 30 {
		t.Fatalf("CPU = %+v", cpu)
	}
	if idle := cpuBetween(ticks{}, ticks{}); idle.Usage != 0 || idle.Idle != 100 {
		t.Fatalf("no ticks = %+v", idle)
	}
}

func TestHistoryRetainsNewestSamples(t *testing.T) {
	s := countingSampler(time.Hour)
	for range HistoryLen + 4 {
		s.sample()
	}
	snap := s.Latest()
	if len(snap.CPU.History) != loadHistoryLen || len(snap.GPU.History) != loadHistoryLen || len(snap.Memory.History) != HistoryLen || len(snap.Network.History) != loadHistoryLen {
		t.Fatalf("history lengths = %d, %d, %d, %d", len(snap.CPU.History), len(snap.GPU.History), len(snap.Memory.History), len(snap.Network.History))
	}
	if len(snap.LoadHistoryAt) != loadHistoryLen || snap.LoadHistoryAt[loadHistoryLen-1] != snap.At || snap.LoadHistoryAt[0] <= 0 {
		t.Fatalf("history times = %v, snapshot time = %d", snap.LoadHistoryAt, snap.At)
	}
	for i, usage := range snap.CPU.History {
		if want := float64(i + 2); usage != want || snap.GPU.History[i] != 0 {
			t.Fatalf("load sample %d: CPU %v, GPU %v", i, usage, snap.GPU.History[i])
		}
		if point := snap.Network.History[i]; point.Down != usage*10 || point.Up != usage*5 {
			t.Fatalf("network sample %d does not align with CPU: %+v", i, point)
		}
	}
	for i := range HistoryLen {
		want := float64(i + 6)
		if snap.Memory.History[i].App != uint64(want) {
			t.Fatalf("point %d: memory %+v", i, snap.Memory.History[i])
		}
	}
	if snap.GPU.Usage != -1 || snap.At == 0 {
		t.Fatalf("snapshot = %+v", snap)
	}
}

func TestSnapshotsDoNotShareHistory(t *testing.T) {
	s := countingSampler(time.Hour)
	first := s.Subscribe(t.Context())
	second := s.Subscribe(t.Context())
	a, b := <-first, <-second
	latest := s.Latest()
	a.CPU.History[0] = 999
	a.GPU.History[0] = 999
	a.LoadHistoryAt[0] = 999
	a.Memory.History[0].App = 999
	a.Network.History[0].Down = 999
	latest.CPU.History[0] = 888
	latest.GPU.History[0] = 888
	latest.LoadHistoryAt[0] = 888
	latest.Memory.History[0].App = 888
	latest.Network.History[0].Down = 888
	if !reflect.DeepEqual(b, s.Latest()) {
		t.Fatal("a reader changed the cache or another subscription")
	}
	for range 2 * HistoryLen {
		s.sample()
	}
	if b.CPU.History[0] != 1 || b.GPU.History[0] != 0 || b.Memory.History[0].App != 1 || b.Network.History[0].Down != 10 || b.Network.History[0].Up != 5 {
		t.Fatal("later samples changed a retained snapshot")
	}
}

func TestSlowSubscriberGetsLatestWithoutBlockingSampling(t *testing.T) {
	s := countingSampler(time.Hour)
	ch := s.Subscribe(t.Context()) // Leave the initial value unread.
	done := make(chan struct{})
	go func() {
		defer close(done)
		for range 100 {
			s.sample()
		}
	}()
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("an unread subscription blocked sampling")
	}
	if snap := <-ch; snap.CPU.Usage != 101 || len(snap.CPU.History) != loadHistoryLen {
		t.Fatalf("latest snapshot = %+v", snap)
	}
}

func TestRunPublishesAndStopsOnCancellation(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	s := countingSampler(time.Millisecond)
	ch := s.Subscribe(ctx)
	<-ch
	done := make(chan struct{})
	go func() { defer close(done); s.Run(ctx) }()
	select {
	case snap := <-ch:
		if snap.CPU.Usage < 2 {
			t.Fatalf("next sample = %+v", snap)
		}
	case <-time.After(time.Second):
		t.Fatal("Run did not publish a sample")
	}
	cancel()
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("Run ignored cancellation")
	}
	closed := make(chan struct{})
	go func() {
		for range ch {
		}
		close(closed)
	}()
	select {
	case <-closed:
	case <-time.After(time.Second):
		t.Fatal("subscription did not close")
	}
}

func TestConcurrentReadersOwnTheirSnapshots(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	s := countingSampler(time.Millisecond)
	done := make(chan struct{})
	go func() { defer close(done); s.Run(ctx) }()
	var readers sync.WaitGroup
	for range 4 {
		readers.Go(func() {
			for range 100 {
				snap := s.Latest()
				snap.CPU.History[0] = -100
				snap.Memory.History[0].App = 9999
				snap.Network.History[0].Down = -100
			}
		})
	}
	for range 20 {
		subCtx, stop := context.WithCancel(ctx)
		ch := s.Subscribe(subCtx)
		snap := <-ch
		snap.GPU.History[0] = -100
		snap.Network.History[0].Up = -100
		stop()
	}
	readers.Wait()
	cancel()
	<-done
	if snap := s.Latest(); snap.CPU.History[0] < 0 || snap.GPU.History[0] < 0 || snap.Memory.History[0].App == 9999 || snap.Network.History[0].Down < 0 || snap.Network.History[0].Up < 0 {
		t.Fatal("a reader's mutations leaked into the sampler")
	}
	if _, ok := <-s.Subscribe(ctx); ok {
		t.Fatal("a canceled context created an active subscription")
	}
}

func TestMemoryDetailAttachesClonedHistory(t *testing.T) {
	s := countingSampler(time.Hour)
	total := uint64(1024)
	s.readDetail = func() MemoryDetail {
		var hist []MemPoint
		if total > 0 {
			hist = []MemPoint{{App: 99, Wired: 2, Compressed: 3}}
		}
		return MemoryDetail{
			Memory:       Memory{Total: total, Used: 512, App: 99, Wired: 2, Compressed: 3, History: hist},
			Apps:         []AppMemory{},
			Unattributed: []ProcessMemory{},
		}
	}

	for range HistoryLen + 4 {
		s.sample()
	}

	want := s.Latest().Memory.History
	if len(want) != HistoryLen {
		t.Fatalf("latest history len = %d, want %d", len(want), HistoryLen)
	}
	got := s.MemoryDetail()
	if !reflect.DeepEqual(got.Memory.History, want) {
		t.Fatalf("MemoryDetail history = %+v, want %+v", got.Memory.History, want)
	}

	got.Memory.History[0].App = 99999
	if !reflect.DeepEqual(s.Latest().Memory.History, want) {
		t.Fatal("mutating MemoryDetail history mutated Latest history")
	}
	if !reflect.DeepEqual(s.MemoryDetail().Memory.History, want) {
		t.Fatal("mutating MemoryDetail history mutated subsequent MemoryDetail history")
	}

	total = 0
	if unavailable := s.MemoryDetail(); len(unavailable.Memory.History) != 0 {
		t.Fatalf("unavailable MemoryDetail history = %+v, want empty", unavailable.Memory.History)
	}
}
