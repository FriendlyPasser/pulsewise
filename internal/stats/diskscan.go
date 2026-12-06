package stats

import (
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
	for _, p := range presets {
		if p.ID == "downloads" {
			return p.Path, presets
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
		if p == "~" {
			p = home
		} else {
			p = filepath.Join(home, p[2:])
		}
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
	if st.Files == nil {
		st.Files = []DiskFile{}
	} else {
		st.Files = slices.Clone(st.Files)
	}
	if st.SkippedSamples == nil {
		st.SkippedSamples = []string{}
	} else {
		st.SkippedSamples = slices.Clone(st.SkippedSamples)
	}
	return st
}

// Start validates root, supersedes any active scan, and starts scanning
// asynchronously. Validation failures preserve the previous scan status.
func (s *DiskScanner) Start(root string) (DiskScanStatus, error) {
	defaultRoot, _ := s.DefaultScopes()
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
	if s.status.State != DiskScanScanning {
		return s.clonedStatusLocked()
	}
	if s.cancel != nil {
		s.cancel()
		s.cancel = nil
	}
	s.status.State = DiskScanCancelled
	s.status.FinishedAt = now.UnixMilli()
	s.status.ElapsedMs = max(now.Sub(s.startedTime).Milliseconds(), 0)
	s.status.Incomplete = true
	return s.clonedStatusLocked()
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
	for dir := filepath.Dir(clean); dir != "/" && dir != "."; dir = filepath.Dir(dir) {
		if strings.HasSuffix(filepath.Base(dir), ".app") {
			return true
		}
	}
	return false
}

func (s *DiskScanner) runScan(ctx context.Context, scanCancel context.CancelFunc, gen uint64, root string) {
	s.runScanWithReader(ctx, scanCancel, gen, root, newScanDirReader(root))
}

func (s *DiskScanner) runScanWithReader(ctx context.Context, scanCancel context.CancelFunc, gen uint64, root string, readDir func(context.Context, string) (scanDirectory, error)) {
	defer scanCancel()

	rootInfo, err := os.Stat(root)
	if err != nil {
		if ctx.Err() != nil {
			s.markAppCancelled(gen)
			return
		}
		s.markError(gen, root, err)
		return
	}
	rootDev, hasDev := statDevice(rootInfo)

	dirs := []string{root}
	top := make(diskFileHeap, 0, s.limit)
	var seenInodes map[fileInode]struct{}
	var scannedFiles, scannedDirs, skippedDirs, qualifying int
	var scannedBytes uint64
	skippedSamples := make([]string, 0, maxSkippedDirSamples)
	lastFlush := time.Now()
	sinceFlush := 0

	flushProgress := func() {
		now := time.Now()
		ranked := top.sortedCopy()
		s.mu.Lock()
		defer s.mu.Unlock()
		if s.status.ID != gen || s.status.State != DiskScanScanning {
			return
		}
		s.status.ElapsedMs = max(now.Sub(s.startedTime).Milliseconds(), 0)
		s.status.ScannedFiles = scannedFiles
		s.status.ScannedDirs = scannedDirs
		s.status.ScannedBytes = scannedBytes
		s.status.SkippedDirs = skippedDirs
		s.status.SkippedSamples = slices.Clone(skippedSamples)
		s.status.Incomplete = skippedDirs > 0
		s.status.Truncated = qualifying > s.limit
		s.status.Files = ranked
	}

	recordSkipped := func(dir string) {
		skippedDirs++
		if len(skippedSamples) < maxSkippedDirSamples {
			skippedSamples = append(skippedSamples, dir)
		}
	}

	maybeFlush := func() {
		sinceFlush++
		if sinceFlush >= progressFlushBatchSize || time.Since(lastFlush) >= progressFlushInterval {
			flushProgress()
			sinceFlush = 0
			lastFlush = time.Now()
		}
	}

	for len(dirs) > 0 {
		if ctx.Err() != nil {
			s.markAppCancelled(gen)
			return
		}
		last := len(dirs) - 1
		dir := dirs[last]
		dirs = dirs[:last]

		entries, err := readDir(ctx, dir)
		if err != nil {
			if ctx.Err() != nil {
				s.markAppCancelled(gen)
				return
			}
			if dir == root {
				s.markError(gen, root, err)
				return
			}
			recordSkipped(dir)
			maybeFlush()
			continue
		}
		scannedDirs++
		maybeFlush()

		for i := range len(entries.legacy) + len(entries.bulk) {
			if ctx.Err() != nil {
				s.markAppCancelled(gen)
				return
			}
			entry, raw := entries.entry(i)
			if entry.mode&os.ModeSymlink != 0 {
				maybeFlush()
				continue
			}
			if !entry.mode.IsDir() && !entry.mode.IsRegular() {
				maybeFlush()
				continue
			}
			var childPath string
			if !entry.singleLink {
				childPath = filepath.Join(dir, entry.name)
			}
			if entry.mode.IsDir() {
				// Avoid scanning the firmlinked Data volume twice when scanning "/".
				if root == "/" && childPath == "/System/Volumes/Data" {
					maybeFlush()
					continue
				}
				info, err := scanEntryInfo(raw, childPath)
				if err != nil {
					if !errors.Is(err, os.ErrNotExist) {
						recordSkipped(childPath)
					}
					maybeFlush()
					continue
				}
				if info.Mode()&os.ModeSymlink != 0 {
					maybeFlush()
					continue
				}
				if hasDev {
					if childDev, ok := statDevice(info); ok && childDev != rootDev {
						maybeFlush()
						continue
					}
				}
				dirs = append(dirs, childPath)
				maybeFlush()
				continue
			}
			fs := regularFileStat{Allocated: entry.allocated, Logical: entry.logical, Nlink: 1}
			if !entry.singleLink {
				info, err := scanEntryInfo(raw, childPath)
				if err != nil || info.Mode()&os.ModeSymlink != 0 {
					maybeFlush()
					continue
				}
				if info.IsDir() {
					if root == "/" && childPath == "/System/Volumes/Data" {
						maybeFlush()
						continue
					}
					if hasDev {
						if childDev, ok := statDevice(info); ok && childDev != rootDev {
							maybeFlush()
							continue
						}
					}
					dirs = append(dirs, childPath)
					maybeFlush()
					continue
				}
				if !info.Mode().IsRegular() {
					maybeFlush()
					continue
				}
				var ok bool
				fs, ok = statRegularFile(info)
				if !ok {
					maybeFlush()
					continue
				}
			}

			scannedFiles++
			if fs.Allocated > 0 {
				dup := false
				if fs.Nlink > 1 {
					if seenInodes == nil {
						seenInodes = make(map[fileInode]struct{})
					}
					inode := fileInode{dev: fs.Dev, ino: fs.Ino}
					if _, seen := seenInodes[inode]; seen {
						dup = true
					} else {
						seenInodes[inode] = struct{}{}
					}
				}
				if !dup {
					scannedBytes += fs.Allocated
					qualifying++
					if childPath == "" {
						if len(top) == s.limit {
							cutoff := top[0]
							if fs.Allocated < cutoff.Size ||
								fs.Allocated == cutoff.Size && (fs.Logical < cutoff.LogicalSize ||
									fs.Logical == cutoff.LogicalSize && cutoff.Dir == dir && entry.name >= cutoff.Name) {
								maybeFlush()
								continue
							}
						}
						childPath = filepath.Join(dir, entry.name)
					}
					candidate := DiskFile{
						Name:        entry.name,
						Dir:         dir,
						Path:        childPath,
						Size:        fs.Allocated,
						LogicalSize: fs.Logical,
					}
					if len(top) < s.limit {
						candidate.Protected = IsProtectedPath(childPath)
						heap.Push(&top, candidate)
					} else if fileBetter(candidate, top[0]) {
						candidate.Protected = IsProtectedPath(childPath)
						top[0] = candidate
						heap.Fix(&top, 0)
					}
				}
			}

			maybeFlush()
		}
	}

	if ctx.Err() != nil {
		s.markAppCancelled(gen)
		return
	}

	now := time.Now()
	ranked := top.sortedCopy()
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.status.ID != gen || s.status.State != DiskScanScanning {
		return
	}
	s.cancel = nil
	s.status.State = DiskScanCompleted
	s.status.FinishedAt = now.UnixMilli()
	s.status.ElapsedMs = max(now.Sub(s.startedTime).Milliseconds(), 0)
	s.status.ScannedFiles = scannedFiles
	s.status.ScannedDirs = scannedDirs
	s.status.ScannedBytes = scannedBytes
	s.status.SkippedDirs = skippedDirs
	s.status.SkippedSamples = slices.Clone(skippedSamples)
	s.status.Incomplete = skippedDirs > 0
	s.status.Truncated = qualifying > s.limit
	s.status.Files = ranked
}

func (s *DiskScanner) markAppCancelled(gen uint64) {
	now := time.Now()
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.status.ID != gen || s.status.State != DiskScanScanning {
		return
	}
	s.cancel = nil
	s.status.State = DiskScanCancelled
	s.status.FinishedAt = now.UnixMilli()
	s.status.ElapsedMs = max(now.Sub(s.startedTime).Milliseconds(), 0)
	s.status.Incomplete = true
}

func (s *DiskScanner) markError(gen uint64, root string, err error) {
	now := time.Now()
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.status.ID != gen || s.status.State != DiskScanScanning {
		return
	}
	s.cancel = nil
	s.status.State = DiskScanError
	s.status.FinishedAt = now.UnixMilli()
	s.status.ElapsedMs = max(now.Sub(s.startedTime).Milliseconds(), 0)
	s.status.SkippedDirs = 1
	s.status.SkippedSamples = []string{root}
	s.status.Incomplete = true
	s.status.Error = err.Error()
}

func fileBetter(a, b DiskFile) bool {
	if a.Size != b.Size {
		return a.Size > b.Size
	}
	if a.LogicalSize != b.LogicalSize {
		return a.LogicalSize > b.LogicalSize
	}
	return a.Path < b.Path
}

type diskFileHeap []DiskFile

func (h diskFileHeap) Len() int           { return len(h) }
func (h diskFileHeap) Less(i, j int) bool { return fileBetter(h[j], h[i]) }
func (h diskFileHeap) Swap(i, j int)      { h[i], h[j] = h[j], h[i] }
func (h *diskFileHeap) Push(x any)        { *h = append(*h, x.(DiskFile)) }
func (h *diskFileHeap) Pop() any {
	old := *h
	n := len(old)
	item := old[n-1]
	*h = old[:n-1]
	return item
}

func (h diskFileHeap) sortedCopy() []DiskFile {
	out := slices.Clone(h)
	if out == nil {
		return []DiskFile{}
	}
	slices.SortFunc(out, func(a, b DiskFile) int {
		if fileBetter(a, b) {
			return -1
		}
		if fileBetter(b, a) {
			return 1
		}
		return 0
	})
	return out
}
