package stats

import (
	"maps"
	"strings"
	"sync"
	"time"
)

// DiskActivity is built only for the detail page. Rates are bytes per second
// across readable processes, not device throughput or a specific volume.
type DiskActivity struct {
	Available bool     `json:"available"`
	Seconds   int64    `json:"seconds"`
	At        int64    `json:"at"`
	History   []IORate `json:"history"`
	Apps      []AppIO  `json:"apps"`
}

type IORate struct {
	Age   float64 `json:"age"`
	Read  float64 `json:"read"`
	Write float64 `json:"write"`
}

type IOUsage struct {
	Read      uint64  `json:"read"`
	Write     uint64  `json:"write"`
	ReadRate  float64 `json:"readRate"`
	WriteRate float64 `json:"writeRate"`
}

type AppIO struct {
	Name      string      `json:"name"`
	Processes []ProcessIO `json:"processes"`
	IOUsage
}

type ProcessIO struct {
	Name string `json:"name"`
	PID  int    `json:"pid"`
	IOUsage
}

type ioBytes struct{ read, write uint64 }

func (b ioBytes) plus(d ioBytes) ioBytes { return ioBytes{b.read + d.read, b.write + d.write} }

type ioCounter struct {
	pid   int
	start uint64
	bytes ioBytes
}

// History shares immutable labels. Neither full executable paths nor the
// live PID cache need to survive a process exit.
type ioOwner struct {
	pid       int
	name, app string
}

type ioProcess struct {
	start    uint64
	seen     time.Duration
	previous ioBytes
	owner    *ioOwner
}

const (
	maxBucketProcesses = 256
	maxIOGap           = 10 * time.Second
	backgroundPoll     = 5 * time.Second
)

type ioChange struct {
	owner *ioOwner
	bytes ioBytes
}

type ioBucket struct {
	at      time.Duration
	total   ioBytes
	changes []ioChange
}

type ioRing struct {
	buckets []ioBucket
	width   time.Duration // zero keeps individual samples
	head    int
	active  map[*ioOwner]ioBytes
}

func newIORing(length int, width time.Duration) ioRing {
	return ioRing{buckets: make([]ioBucket, length), width: width, active: make(map[*ioOwner]ioBytes)}
}

func (r *ioRing) advance(at time.Duration) {
	b := &r.buckets[r.head]
	if r.width == 0 || at/r.width != b.at/r.width {
		// Only the open bucket needs random access. Store finished
		// buckets as dense slices and reuse their space on the next lap.
		if cap(b.changes) < len(r.active) {
			b.changes = make([]ioChange, 0, len(r.active))
		}
		for owner, v := range r.active {
			b.changes = append(b.changes, ioChange{owner, v})
		}
		clear(r.active)
		r.head = (r.head + 1) % len(r.buckets)
		b = &r.buckets[r.head]
		clear(b.changes)
		b.changes = b.changes[:0]
		b.total = ioBytes{}
	}
	b.at = at
}

func (r *ioRing) add(owner *ioOwner, delta ioBytes) {
	// A fork-heavy workload must not grow history without bound. Preserve
	// bytes from additional processes in the unnamed "Other" group.
	if len(r.active) >= maxBucketProcesses {
		if _, exists := r.active[owner]; !exists {
			owner = nil
		}
	}
	r.active[owner] = r.active[owner].plus(delta)
	b := &r.buckets[r.head]
	b.total = b.total.plus(delta)
}

type diskTracker struct {
	mu                            sync.Mutex
	read                          func() ([]ioCounter, uint64)
	identity                      func(int) rawProcess
	live                          map[int]*ioProcess
	links                         map[int]processLink
	samples, minutes, fiveMinutes ioRing
	first, last, elapsed          time.Duration
	lastMach                      uint64
	available                     bool
	fastUntil, lastTick           time.Duration
}

func newDiskTracker() *diskTracker {
	return &diskTracker{
		read:        newIOReader(),
		identity:    newIdentityReader(),
		live:        make(map[int]*ioProcess),
		links:       make(map[int]processLink),
		samples:     newIORing(302, 0),
		minutes:     newIORing(60, time.Minute),
		fiveMinutes: newIORing(288, 5*time.Minute),
	}
}

// Share the existing one-second system tick. A short lease expires even
// if a webview is destroyed without sending a visibility event.
func (t *diskTracker) tick(at time.Duration) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.lastTick = at
	// Allow half a tick of jitter so a slightly early timer does not skip a poll.
	if t.last != 0 && at > t.fastUntil && at-t.last < backgroundPoll-500*time.Millisecond {
		return
	}
	rows, mach := t.read()
	t.record(at, mach, rows)
}

func (t *diskTracker) record(at time.Duration, mach uint64, rows []ioCounter) {
	dt := at - t.last
	valid := t.available && dt > 0 && dt <= maxIOGap
	t.available = len(rows) > 0
	if t.first == 0 && t.available {
		t.first = at
	}
	t.elapsed = 0
	if valid && t.available {
		t.elapsed = dt
	}
	t.samples.advance(at)
	t.minutes.advance(at)
	t.fiveMinutes.advance(at)

	// Populate links before resolving newly observed helpers, independent
	// of the order in which the kernel returns PIDs.
	for _, row := range rows {
		p := t.live[row.pid]
		if p == nil || p.start != row.start {
			raw := t.identity(row.pid)
			link := raw.link()
			link.app = strings.Clone(link.app)
			t.links[row.pid] = link
			name := strings.Clone(executableName(raw.path, raw.name))
			p = &ioProcess{start: row.start, owner: &ioOwner{pid: row.pid, name: name}}
			t.live[row.pid] = p
			// Only count initial bytes if this instance was born after the
			// previous poll. Never import pre-launch lifetime totals.
			if row.start <= t.lastMach {
				p.previous = row.bytes
			}
		}
		p.seen = at
	}
	for pid, p := range t.live {
		if p.seen != at {
			delete(t.live, pid)
			delete(t.links, pid)
		}
	}
	for _, row := range rows {
		p := t.live[row.pid]
		prev, cur := p.previous, row.bytes
		p.previous = cur
		if !valid || prev == cur {
			continue
		}
		var delta ioBytes
		if cur.read >= prev.read {
			delta.read = cur.read - prev.read
		}
		if cur.write >= prev.write {
			delta.write = cur.write - prev.write
		}
		if delta == (ioBytes{}) {
			continue
		}
		if p.owner.app == "" {
			p.owner.app = resolveApp(row.pid, t.links)
			if p.owner.app == "" {
				p.owner.app = p.owner.name
			}
		}
		t.samples.add(p.owner, delta)
		t.minutes.add(p.owner, delta)
		t.fiveMinutes.add(p.owner, delta)
	}
	t.last, t.lastMach = at, mach
}

// DiskRates supplies only the short, newest-first trace for the visible
// overview. Never build a process ranking or copy it into tray snapshots.
func (s *Sampler) DiskRates() []IORate {
	t := s.io
	t.mu.Lock()
	defer t.mu.Unlock()
	t.fastUntil = time.Duration(continuousNow()) + 2500*time.Millisecond
	if !t.available {
		return []IORate{}
	}
	// Background samples are five seconds apart. Anchor the first frame
	// to the most recent system tick so old points don't jump on opening.
	return t.chart(t.lastTick, 25*time.Second)
}

func (s *Sampler) DiskActivity(window time.Duration) DiskActivity {
	return s.io.detail(window, time.Duration(continuousNow()))
}

func (t *diskTracker) detail(window, now time.Duration) DiskActivity {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.fastUntil = now + 2500*time.Millisecond
	d := DiskActivity{Available: t.available, Apps: []AppIO{}, History: []IORate{}}
	if t.first == 0 {
		return d
	}
	d.Seconds = int64(min(window, t.last-t.first) / time.Second)
	ring := &t.samples
	switch window {
	case time.Hour:
		ring = &t.minutes
	case 24 * time.Hour:
		ring = &t.fiveMinutes
	}
	d.Apps = t.groupActivity(ring, window)
	d.At = t.last.Milliseconds()
	// The page scrolls a few seconds behind the newest sample, so it needs
	// a little history beyond the minute it shows.
	d.History = t.chart(t.last, time.Minute+5*time.Second)
	return d
}

func (t *diskTracker) groupActivity(ring *ioRing, window time.Duration) []AppIO {
	// Only include whole buckets at the older edge. The current minute
	// (or five-minute interval) is still being accumulated.
	cutoff := t.last - window
	if ring.width != 0 && cutoff >= 0 {
		cutoff = cutoff.Truncate(ring.width) + ring.width - 1
	}
	byOwner := maps.Clone(ring.active)
	for i := range ring.buckets {
		b := &ring.buckets[i]
		if b.at <= cutoff {
			continue
		}
		for _, c := range b.changes {
			byOwner[c.owner] = byOwner[c.owner].plus(c.bytes)
		}
	}
	current := t.samples.active
	// A longer bucket may have overflowed before the newest sample.
	// Charge its unlisted rates to the same Other row as its bytes.
	if _, overflow := ring.active[nil]; overflow {
		current = maps.Clone(current)
		for owner, delta := range current {
			if _, found := ring.active[owner]; !found {
				current[nil] = current[nil].plus(delta)
				delete(current, owner)
			}
		}
	}
	apps := make([]AppIO, 0)
	byApp := make(map[string]int)
	for owner, v := range byOwner {
		u := IOUsage{Read: v.read, Write: v.write}
		if t.elapsed > 0 {
			cur := current[owner]
			u.ReadRate = float64(cur.read) / t.elapsed.Seconds()
			u.WriteRate = float64(cur.write) / t.elapsed.Seconds()
		}
		name := ""
		if owner != nil {
			name = owner.app
		}
		idx, exists := byApp[name]
		if !exists {
			idx = len(apps)
			byApp[name] = idx
			apps = append(apps, AppIO{Name: name})
		}
		app := &apps[idx]
		app.Read += u.Read
		app.Write += u.Write
		app.ReadRate += u.ReadRate
		app.WriteRate += u.WriteRate
		if owner != nil {
			app.Processes = append(app.Processes, ProcessIO{Name: owner.name, PID: owner.pid, IOUsage: u})
		}
	}
	return apps
}

func (t *diskTracker) chart(end, span time.Duration) []IORate {
	points := make([]IORate, 0, int(span/time.Second)+1)
	// Chart points use real spacing when the page switches between
	// background and foreground sampling. Never draw across sleep.
	for i := t.samples.head; ; {
		b := t.samples.buckets[i]
		i = (i + len(t.samples.buckets) - 1) % len(t.samples.buckets)
		prev := t.samples.buckets[i].at
		if prev == 0 || b.at <= end-span || b.at <= prev || b.at-prev > maxIOGap {
			break
		}
		secs := (b.at - prev).Seconds()
		points = append(points, IORate{(end - b.at).Seconds(), float64(b.total.read) / secs, float64(b.total.write) / secs})
	}
	return points
}
