package stats

import (
	"cmp"
	"slices"
	"strings"
	"time"
)

type rawProcess struct {
	pid    int
	ppid   int
	rpid   int
	name   string
	path   string
	memory uint64
}

// ReadMemoryDetail captures current-user process memory footprints grouped by
// owning application alongside system memory totals.
func ReadMemoryDetail() MemoryDetail {
	d := groupProcesses(readProcesses())
	m := readMemory()
	if m.Total > 0 {
		m.History = []MemPoint{{App: m.App, Wired: m.Wired, Compressed: m.Compressed}}
	}
	d.Memory = m
	d.At = time.Now().UnixMilli()
	return d
}

func groupProcesses(procs []rawProcess) MemoryDetail {
	detail := MemoryDetail{
		Apps:         []AppMemory{},
		Unattributed: []ProcessMemory{},
	}
	links := make(map[int]processLink, len(procs))
	for _, p := range procs {
		if p.pid <= 0 || p.memory == 0 {
			continue
		}
		links[p.pid] = p.link()
	}

	appIndex := make(map[string]int)
	for _, p := range procs {
		if p.pid <= 0 || p.memory == 0 {
			continue
		}
		proc := ProcessMemory{
			PID:    p.pid,
			Name:   executableName(p.path, p.name),
			Memory: p.memory,
		}
		app := resolveApp(p.pid, links)
		if app == "" {
			detail.Unattributed = append(detail.Unattributed, proc)
			detail.UnattributedMemory += proc.Memory
			continue
		}
		idx, ok := appIndex[app]
		if !ok {
			idx = len(detail.Apps)
			appIndex[app] = idx
			detail.Apps = append(detail.Apps, AppMemory{Name: app})
		}
		detail.Apps[idx].Memory += proc.Memory
		detail.Apps[idx].Processes = append(detail.Apps[idx].Processes, proc)
	}

	for i := range detail.Apps {
		slices.SortFunc(detail.Apps[i].Processes, compareProcessMemory)
	}
	slices.SortFunc(detail.Apps, func(a, b AppMemory) int {
		return cmp.Or(cmp.Compare(b.Memory, a.Memory), cmp.Compare(a.Name, b.Name))
	})
	slices.SortFunc(detail.Unattributed, compareProcessMemory)
	return detail
}

func compareProcessMemory(a, b ProcessMemory) int {
	return cmp.Or(cmp.Compare(b.Memory, a.Memory), cmp.Compare(a.PID, b.PID))
}

type processLink struct {
	ppid, rpid int
	app        string
}

func (p rawProcess) link() processLink {
	return processLink{p.ppid, p.rpid, outermostAppName(p.path)}
}

func resolveApp(pid int, links map[int]processLink) string {
	var seen [32]int
	for i := range seen {
		if pid <= 1 || slices.Contains(seen[:i], pid) {
			return ""
		}
		seen[i] = pid
		p := links[pid]
		if p.app != "" {
			return p.app
		}
		if p.rpid > 1 && p.rpid != pid {
			if app := links[p.rpid].app; app != "" {
				return app
			}
		}
		if p.ppid > 1 && p.ppid != pid {
			pid = p.ppid
		} else {
			pid = p.rpid
		}
	}
	return ""
}

// outermostAppName extracts the outermost .app or .app.bundle directory name
// so nested helper bundles and Chromium code_sign_clone bundles collapse into
// their owning application.
func outermostAppName(path string) string {
	app := strings.Index(path, ".app/Contents/")
	bundle := strings.Index(path, ".app.bundle/Contents/")
	if bundle >= 0 && (app < 0 || bundle < app) {
		return strings.TrimSuffix(executableName(path[:bundle], ""), ".app")
	}
	if app < 0 {
		return ""
	}
	return executableName(path[:app], "")
}

func executableName(path, fallback string) string {
	if name := path[strings.LastIndexByte(path, '/')+1:]; name != "" {
		return name
	}
	return fallback
}
