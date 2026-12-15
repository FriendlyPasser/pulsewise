package stats

import (
	"slices"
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
	ranking *ioRanking // built on demand for a whole-bucket window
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
		r.ranking = nil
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
	if r.ranking != nil {
		r.ranking.add(owner, delta)
	}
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

// Accumulate directly into the output layout. Positions use process identity,
// not PID, since a PID can recur in the same window.
type ioRanking struct {
	apps    []AppIO
	byApp   map[string]int
	byOwner map[*ioOwner]ioPosition
}

type ioPosition struct{ app, process int }

func (r *ioRanking) add(owner *ioOwner, delta ioBytes) {
	pos, ok := r.byOwner[owner]
	if !ok {
		name := ""
		if owner != nil {
			name = owner.app
		}
		idx, exists := r.byApp[name]
		if !exists {
			idx = len(r.apps)
			r.byApp[name] = idx
			r.apps = append(r.apps, AppIO{Name: name})
		}
		app := &r.apps[idx]
		pos = ioPosition{idx, len(app.Processes)}
		r.byOwner[owner] = pos
		if owner != nil {
			app.Processes = append(app.Processes, ProcessIO{Name: owner.name, PID: owner.pid})
		}
	}
	app := &r.apps[pos.app]
	app.Read += delta.read
	app.Write += delta.write
	if owner != nil {
		p := &app.Processes[pos.process]
		p.Read += delta.read
		p.Write += delta.write
	}
}

func (r *ioRing) rank(cutoff time.Duration) *ioRanking {
	if r.ranking != nil {
		return r.ranking
	}
	result := &ioRanking{apps: []AppIO{}, byApp: make(map[string]int), byOwner: make(map[*ioOwner]ioPosition)}
	// For 1h and 24h the cutoff moves only when advance opens a new
	// bucket. Until then, add just the incoming deltas. The two short
	// windows share one ring and have independent, moving cutoffs.
	if r.width != 0 {
		if cutoff >= 0 {
			cutoff = cutoff.Truncate(r.width) + r.width - 1
		}
		r.ranking = result
	}
	for owner, v := range r.active {
		result.add(owner, v)
	}
	for _, b := range r.buckets {
		if b.at <= cutoff {
			continue
		}
		for _, c := range b.changes {
			result.add(c.owner, c.bytes)
		}
	}
	return result
}

func (t *diskTracker) groupActivity(ring *ioRing, window time.Duration) []AppIO {
	rank := ring.rank(t.last - window)
	apps := rank.apps
	// Keep rates and caller mutations out of retained totals.
	if ring.ranking != nil {
		apps = slices.Clone(apps)
		for i := range apps {
			apps[i].Processes = slices.Clone(apps[i].Processes)
		}
	}
	if t.elapsed > 0 {
		for owner, v := range t.samples.active {
			// A coarse bucket can overflow before the newest sample.
			if _, ok := ring.active[owner]; !ok {
				owner = nil
			}
			pos := rank.byOwner[owner]
			app := &apps[pos.app]
			read, write := float64(v.read)/t.elapsed.Seconds(), float64(v.write)/t.elapsed.Seconds()
			app.ReadRate += read
			app.WriteRate += write
			if owner != nil {
				p := &app.Processes[pos.process]
				p.ReadRate, p.WriteRate = read, write
			}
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
