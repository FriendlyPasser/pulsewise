package stats

import (
	"cmp"
	"container/heap"
	"context"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"
)

const (
	DefaultDiskScanLimit   = 100
	maxSkippedDirSamples   = 5
	progressFlushInterval  = 150 * time.Millisecond
	progressFlushBatchSize = 512
)

var (
	ErrInvalidScanRoot  = errors.New("invalid scan root")
	ErrScanRootNotFound = errors.New("scan root does not exist")
	ErrScanRootNotDir   = errors.New("scan root is not a directory")
)

type DiskScanState string

const (
	DiskScanIdle      DiskScanState = "idle"
	DiskScanScanning  DiskScanState = "scanning"
	DiskScanCompleted DiskScanState = "completed"
	DiskScanCancelled DiskScanState = "cancelled"
	DiskScanError     DiskScanState = "error"
)

type DiskFile struct {
	Name        string `json:"name"`
	Dir         string `json:"dir"`
	Path        string `json:"path"`
	Size        uint64 `json:"size"`        // allocated on-disk bytes (st_blocks * 512 on Darwin)
	LogicalSize uint64 `json:"logicalSize"` // logical st_size bytes
	Protected   bool   `json:"protected"`   // see IsProtectedPath
}

type DiskScopePreset struct {
	ID   string `json:"id"`   // "downloads", "desktop", "documents", "home"
	Path string `json:"path"` // cleaned absolute path
}

type DiskScanStatus struct {
	ID             uint64        `json:"id"`
	State          DiskScanState `json:"state"`
	Root           string        `json:"root"`
	StartedAt      int64         `json:"startedAt,omitempty"`
	FinishedAt     int64         `json:"finishedAt,omitempty"`
	ElapsedMs      int64         `json:"elapsedMs"`
	ScannedFiles   int           `json:"scannedFiles"`
	ScannedDirs    int           `json:"scannedDirs"`
	ScannedBytes   uint64        `json:"scannedBytes"`
	SkippedDirs    int           `json:"skippedDirs"`
	SkippedSamples []string      `json:"skippedSamples"`
	Incomplete     bool          `json:"incomplete"`
	Truncated      bool          `json:"truncated"`
	Error          string        `json:"error,omitempty"`
	Files          []DiskFile    `json:"files"`
	Limit          int           `json:"limit"`
}

type regularFileStat struct {
	Allocated uint64
	Logical   uint64
	Dev       uint64
	Ino       uint64
	Nlink     uint64
}

type fileInode struct {
	dev uint64
	ino uint64
}

type bulkScanEntry struct {
	name       string
	mode       os.FileMode
	allocated  uint64
	logical    uint64
	singleLink bool
}

type scanDirectory struct {
	legacy []os.DirEntry
	bulk   []bulkScanEntry
}

func readLegacyScanDirectory(_ context.Context, dir string) (scanDirectory, error) {
	entries, err := os.ReadDir(dir)
	return scanDirectory{legacy: entries}, err
}

func (d scanDirectory) entry(i int) (bulkScanEntry, os.DirEntry) {
	if d.bulk != nil {
		return d.bulk[i], nil
	}
	raw := d.legacy[i]
	return bulkScanEntry{name: raw.Name(), mode: raw.Type()}, raw
}

func scanEntryInfo(raw os.DirEntry, path string) (os.FileInfo, error) {
	if raw != nil {
		return raw.Info()
	}
	return os.Lstat(path)
}

// DefaultDiskScopes returns the default starting folder (Downloads when
// available) and existing preset scan directories under home.
func DefaultDiskScopes(home string) (defaultRoot string, presets []DiskScopePreset) {
	if home == "" {
		var err error
		home, err = os.UserHomeDir()
		if err != nil || home == "" {
			return "", []DiskScopePreset{}
		}
	}
	home = filepath.Clean(home)
	candidates := []DiskScopePreset{
		{ID: "downloads", Path: filepath.Join(home, "Downloads")},
		{ID: "desktop", Path: filepath.Join(home, "Desktop")},
		{ID: "documents", Path: filepath.Join(home, "Documents")},
		{ID: "home", Path: home},
	}
	presets = make([]DiskScopePreset, 0, len(candidates))
	for _, c := range candidates {
		info, err := os.Stat(c.Path)
		if err == nil && info.IsDir() {
			presets = append(presets, c)
		}
	}
	if len(presets) > 0 {
		return presets[0].Path, presets
	}
	return home, presets
}

// ResolveScanRoot normalizes and validates a user-chosen scan directory.
func ResolveScanRoot(raw, defaultRoot, home string) (string, error) {
	p := strings.TrimSpace(raw)
	if p == "" {
		p = strings.TrimSpace(defaultRoot)
	}
	if p == "" || strings.ContainsRune(p, 0) {
		return "", ErrInvalidScanRoot
	}
	if p == "~" || strings.HasPrefix(p, "~/") {
		if home == "" {
			var err error
			home, err = os.UserHomeDir()
			if err != nil || home == "" {
				return "", ErrInvalidScanRoot
			}
		}
		p = filepath.Join(home, p[1:])
	}
	if !filepath.IsAbs(p) {
		return "", ErrInvalidScanRoot
	}
	clean := filepath.Clean(p)
	info, err := os.Stat(clean)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return "", ErrScanRootNotFound
		}
		return "", err
	}
	if !info.IsDir() {
		return "", ErrScanRootNotDir
	}
	return clean, nil
}

// DiskScanner runs one on-demand large-file directory scan at a time and
// keeps bounded top-N results plus live progress snapshots.
type DiskScanner struct {
	appCtx context.Context
	limit  int
	home   string

	mu          sync.Mutex
	cancel      context.CancelFunc
	status      DiskScanStatus
	startedTime time.Time
}

func NewDiskScanner(ctx context.Context) *DiskScanner {
	return newDiskScanner(ctx, DefaultDiskScanLimit, "")
}

func newDiskScanner(ctx context.Context, limit int, home string) *DiskScanner {
	if ctx == nil {
		ctx = context.Background()
	}
	if limit <= 0 {
		limit = DefaultDiskScanLimit
	}
	return &DiskScanner{
		appCtx: ctx,
		limit:  limit,
		home:   home,
		status: DiskScanStatus{
			State:          DiskScanIdle,
			SkippedSamples: []string{},
			Files:          []DiskFile{},
			Limit:          limit,
		},
	}
}

func (s *DiskScanner) DefaultScopes() (string, []DiskScopePreset) {
	return DefaultDiskScopes(s.home)
}

func (s *DiskScanner) Status() DiskScanStatus {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.clonedStatusLocked()
}

func (s *DiskScanner) clonedStatusLocked() DiskScanStatus {
	st := s.status
	if st.State == DiskScanScanning && !s.startedTime.IsZero() {
		st.ElapsedMs = max(time.Since(s.startedTime).Milliseconds(), 0)
	}
	st.Files = append([]DiskFile{}, st.Files...)
	st.SkippedSamples = append([]string{}, st.SkippedSamples...)
	return st
}

// Start validates root, supersedes any active scan, and starts scanning
// asynchronously. Validation failures preserve the previous scan status.
func (s *DiskScanner) Start(root string) (DiskScanStatus, error) {
	var defaultRoot string
	if strings.TrimSpace(root) == "" {
		defaultRoot, _ = s.DefaultScopes()
	}
	cleanRoot, err := ResolveScanRoot(root, defaultRoot, s.home)
	if err != nil {
		return s.Status(), err
	}

	now := time.Now()
	s.mu.Lock()
	if s.cancel != nil {
		s.cancel()
		s.cancel = nil
	}
	gen := s.status.ID + 1
	scanCtx, scanCancel := context.WithCancel(s.appCtx)
	s.cancel = scanCancel
	s.startedTime = now
	s.status = DiskScanStatus{
		ID:             gen,
		State:          DiskScanScanning,
		Root:           cleanRoot,
		StartedAt:      now.UnixMilli(),
		SkippedSamples: []string{},
		Files:          []DiskFile{},
		Limit:          s.limit,
	}
	out := s.clonedStatusLocked()
	s.mu.Unlock()

	go s.runScan(scanCtx, scanCancel, gen, cleanRoot)
	return out, nil
}

// Cancel stops the active scan, if any, preserving partial progress.
func (s *DiskScanner) Cancel() DiskScanStatus {
	now := time.Now()
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.status.State == DiskScanScanning {
		if s.cancel != nil {
			s.cancel()
		}
		s.finishLocked(DiskScanCancelled, now)
	}
	return s.clonedStatusLocked()
}

func (s *DiskScanner) finishLocked(state DiskScanState, now time.Time) {
	s.cancel = nil
	s.status.State = state
	s.status.FinishedAt = now.UnixMilli()
	s.status.ElapsedMs = max(now.Sub(s.startedTime).Milliseconds(), 0)
	s.status.Incomplete = state != DiskScanCompleted || s.status.SkippedDirs > 0
}

// Remove drops path from a finished scan's results after the file left the
// disk, so totals keep matching the list without a rescan. It refuses while a
// scan is running because the next progress flush would bring the file back.
func (s *DiskScanner) Remove(path string) (DiskScanStatus, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.status.State == DiskScanScanning {
		return s.clonedStatusLocked(), false
	}
	i := slices.IndexFunc(s.status.Files, func(f DiskFile) bool { return f.Path == path })
	if i < 0 {
		return s.clonedStatusLocked(), false
	}
	size := s.status.Files[i].Size
	s.status.Files = slices.Delete(s.status.Files, i, i+1)
	if s.status.ScannedFiles > 0 {
		s.status.ScannedFiles--
	}
	s.status.ScannedBytes -= min(size, s.status.ScannedBytes)
	return s.clonedStatusLocked(), true
}

// IsProtectedPath reports whether path lies under the system-owned /System or
// /Library trees, or inside an application bundle, where removing a single
// file can break macOS or the app.
func IsProtectedPath(path string) bool {
	// APFS volumes are case-insensitive by default, and a scan root typed as
	// "/library" yields child paths in that spelling.
	clean := strings.ToLower(filepath.Clean(path))
	for _, root := range []string{"/system", "/library"} {
		if clean == root || strings.HasPrefix(clean, root+"/") {
			return true
		}
	}
	return strings.Contains(clean, ".app/")
}

func (s *DiskScanner) runScan(ctx context.Context, scanCancel context.CancelFunc, gen uint64, root string) {
	s.runScanWithReader(ctx, scanCancel, gen, root, newScanDirReader(root))
}

func (s *DiskScanner) runScanWithReader(ctx context.Context, scanCancel context.CancelFunc, gen uint64, root string, readDir func(context.Context, string) (scanDirectory, error)) {
	defer scanCancel()
	top := make(diskFileHeap, 0, s.limit)
	progress := DiskScanStatus{ID: gen, Root: root, Limit: s.limit}
	var changed bool
	publish := func(state DiskScanState, err error) {
		if changed {
			progress.Files = slices.Clone(top)
			slices.SortFunc(progress.Files, compareFiles)
			changed = false
		}
		s.mu.Lock()
		defer s.mu.Unlock()
		if s.status.ID != gen || s.status.State != DiskScanScanning {
			return
		}
		progress.StartedAt, progress.State = s.status.StartedAt, state
		s.status = progress
		if err != nil {
			s.status.Error = err.Error()
		}
		if state != DiskScanScanning {
			s.finishLocked(state, time.Now())
		}
	}
	skip := func(dir string) {
		progress.Incomplete = true
		progress.SkippedDirs++
		// Published snapshots only read the prefix already appended.
		if len(progress.SkippedSamples) < maxSkippedDirSamples {
			progress.SkippedSamples = append(progress.SkippedSamples, dir)
		}
	}
	fail := func(err error) {
		if ctx.Err() != nil {
			publish(DiskScanCancelled, nil)
			return
		}
		skip(root)
		publish(DiskScanError, err)
	}
	info, err := os.Stat(root)
	if err != nil {
		fail(err)
		return
	}
	rootDev, hasDev := statDevice(info)
	dirs := []string{root}
	seen := make(map[fileInode]bool)
	lastFlush := time.Now()
	pending := 0
	checkpoint := func() bool {
		if ctx.Err() != nil {
			return false
		}
		pending++
		if pending >= progressFlushBatchSize || time.Since(lastFlush) >= progressFlushInterval {
			publish(DiskScanScanning, nil)
			pending = 0
			lastFlush = time.Now()
		}
		return true
	}

	for len(dirs) > 0 && checkpoint() {
		last := len(dirs) - 1
		dir := dirs[last]
		dirs = dirs[:last]
		entries, err := readDir(ctx, dir)
		if err != nil {
			if dir == root || ctx.Err() != nil {
				fail(err)
				return
			}
			skip(dir)
			continue
		}
		progress.ScannedDirs++
		// Directory paths are clean and both readers supply a single basename.
		prefix := strings.TrimSuffix(dir, "/") + "/"
		for i := range len(entries.legacy) + len(entries.bulk) {
			if !checkpoint() {
				publish(DiskScanCancelled, nil)
				return
			}
			entry, raw := entries.entry(i)
			if !entry.mode.IsDir() && !entry.mode.IsRegular() {
				continue
			}

			fs := regularFileStat{Allocated: entry.allocated, Logical: entry.logical, Nlink: 1}
			if !entry.singleLink {
				path := prefix + entry.name
				info, err := scanEntryInfo(raw, path)
				if err != nil {
					if entry.mode.IsDir() && !errors.Is(err, os.ErrNotExist) {
						skip(path)
					}
					continue
				}
				if info.IsDir() {
					// Do not traverse the firmlinked Data volume twice or cross mounts.
					dev, ok := statDevice(info)
					if root == "/" && path == "/System/Volumes/Data" || hasDev && ok && dev != rootDev {
						continue
					}
					dirs = append(dirs, path)
					continue
				}
				if !info.Mode().IsRegular() {
					continue
				}
				var ok bool
				fs, ok = statRegularFile(info)
				if !ok {
					continue
				}
			}

			progress.ScannedFiles++
			if fs.Allocated == 0 {
				continue
			}
			if fs.Nlink > 1 {
				inode := fileInode{fs.Dev, fs.Ino}
				if seen[inode] {
					continue
				}
				seen[inode] = true
			}
			progress.ScannedBytes += fs.Allocated
			if len(top) == s.limit {
				progress.Truncated = true
				// Compare size first to avoid building paths for discarded files.
				worst := top[0]
				if fs.Allocated < worst.Size || fs.Allocated == worst.Size && fs.Logical < worst.LogicalSize {
					continue
				}
				if fs.Allocated == worst.Size && fs.Logical == worst.LogicalSize {
					// Compare prefix+name lexically without allocating the concatenation.
					tail, shared := strings.CutPrefix(worst.Path, prefix)
					if shared && entry.name >= tail || !shared && prefix > worst.Path {
						continue
					}
				}
			}
			path := prefix + entry.name
			file := DiskFile{Name: entry.name, Dir: dir, Path: path, Size: fs.Allocated, LogicalSize: fs.Logical, Protected: IsProtectedPath(path)}
			if len(top) < s.limit {
				heap.Push(&top, file)
			} else {
				top[0] = file
				heap.Fix(&top, 0)
			}
			changed = true
		}
	}
	if ctx.Err() != nil {
		publish(DiskScanCancelled, nil)
	} else {
		publish(DiskScanCompleted, nil)
	}
}

func compareFiles(a, b DiskFile) int {
	if a.Size != b.Size {
		return cmp.Compare(b.Size, a.Size)
	}
	if a.LogicalSize != b.LogicalSize {
		return cmp.Compare(b.LogicalSize, a.LogicalSize)
	}
	return strings.Compare(a.Path, b.Path)
}

type diskFileHeap []DiskFile

func (h diskFileHeap) Len() int           { return len(h) }
func (h diskFileHeap) Less(i, j int) bool { return compareFiles(h[i], h[j]) > 0 }
func (h diskFileHeap) Swap(i, j int)      { h[i], h[j] = h[j], h[i] }
func (h *diskFileHeap) Push(x any)        { *h = append(*h, x.(DiskFile)) }
func (h *diskFileHeap) Pop() any {
	old := *h
	n := len(old)
	item := old[n-1]
	*h = old[:n-1]
	return item
}
