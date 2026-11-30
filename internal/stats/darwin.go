//go:build darwin

package stats

/*
#cgo LDFLAGS: -framework IOKit -framework CoreFoundation
#include <mach/mach.h>
#include <mach/mach_host.h>
#include <sys/sysctl.h>
#include <IOKit/IOKitLib.h>
#include <CoreFoundation/CoreFoundation.h>

// cpu_ticks fills the machine's CPU ticks since boot, summed over all cores.
static int cpu_ticks(unsigned long long *user, unsigned long long *sys,
                     unsigned long long *idle, unsigned long long *nice) {
	host_cpu_load_info_data_t info;
	mach_msg_type_number_t count = HOST_CPU_LOAD_INFO_COUNT;
	if (host_statistics(mach_host_self(), HOST_CPU_LOAD_INFO, (host_info_t)&info, &count) != KERN_SUCCESS)
		return -1;
	*user = info.cpu_ticks[CPU_STATE_USER];
	*sys = info.cpu_ticks[CPU_STATE_SYSTEM];
	*idle = info.cpu_ticks[CPU_STATE_IDLE];
	*nice = info.cpu_ticks[CPU_STATE_NICE];
	return 0;
}

// vm_pages reads the page counts Activity Monitor's memory tab is made of.
static int vm_pages(unsigned long long *internal, unsigned long long *purgeable,
                    unsigned long long *wired, unsigned long long *compressed,
                    unsigned long long *pagesize) {
	vm_statistics64_data_t vm;
	mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
	if (host_statistics64(mach_host_self(), HOST_VM_INFO64, (host_info64_t)&vm, &count) != KERN_SUCCESS)
		return -1;
	vm_size_t ps;
	host_page_size(mach_host_self(), &ps);
	*internal = vm.internal_page_count;
	*purgeable = vm.purgeable_count;
	*wired = vm.wire_count;
	*compressed = vm.compressor_page_count;
	*pagesize = ps;
	return 0;
}

static unsigned long long mem_total(void) {
	unsigned long long v = 0;
	size_t n = sizeof(v);
	sysctlbyname("hw.memsize", &v, &n, NULL, 0);
	return v;
}

static unsigned long long swap_used(void) {
	struct xsw_usage u;
	size_t n = sizeof(u);
	if (sysctlbyname("vm.swapusage", &u, &n, NULL, 0) != 0)
		return 0;
	return u.xsu_used;
}

static long long num_of(CFDictionaryRef d, const char *key) {
	CFStringRef k = CFStringCreateWithCString(NULL, key, kCFStringEncodingUTF8);
	CFTypeRef v = CFDictionaryGetValue(d, k);
	CFRelease(k);
	long long out = -1;
	if (v && CFGetTypeID(v) == CFNumberGetTypeID())
		CFNumberGetValue((CFNumberRef)v, kCFNumberLongLongType, &out);
	return out;
}

// gpu_find returns the first IOAccelerator whose driver publishes
// PerformanceStatistics (no root needed), that dictionary in *perf. It copies
// one property, not the whole dictionary, as it runs every sample.
static io_object_t gpu_find(CFDictionaryRef *perf) {
	io_iterator_t it;
	if (IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching("IOAccelerator"), &it) != KERN_SUCCESS)
		return 0;
	io_object_t svc;
	while ((svc = IOIteratorNext(it)) != 0) {
		CFTypeRef p = IORegistryEntryCreateCFProperty(svc, CFSTR("PerformanceStatistics"), kCFAllocatorDefault, 0);
		if (p && CFGetTypeID(p) == CFDictionaryGetTypeID()) {
			*perf = (CFDictionaryRef)p;
			break;
		}
		if (p) CFRelease(p);
		IOObjectRelease(svc);
	}
	IOObjectRelease(it);
	return svc;
}

static int gpu_util(int *util) {
	CFDictionaryRef perf;
	io_object_t svc = gpu_find(&perf);
	if (!svc) return -1;
	*util = (int)num_of(perf, "Device Utilization %");
	CFRelease(perf);
	IOObjectRelease(svc);
	return 0;
}

// gpu_static reads the GPU's name and core count, which never change.
static int gpu_static(int *cores, char *model, int modelLen) {
	CFDictionaryRef perf;
	io_object_t svc = gpu_find(&perf);
	if (!svc) return -1;
	CFRelease(perf);
	long long n = -1;
	CFTypeRef c = IORegistryEntryCreateCFProperty(svc, CFSTR("gpu-core-count"), kCFAllocatorDefault, 0);
	if (c) {
		if (CFGetTypeID(c) == CFNumberGetTypeID())
			CFNumberGetValue((CFNumberRef)c, kCFNumberLongLongType, &n);
		CFRelease(c);
	}
	*cores = (int)n;
	CFTypeRef m = IORegistryEntryCreateCFProperty(svc, CFSTR("model"), kCFAllocatorDefault, 0);
	if (m) {
		if (CFGetTypeID(m) == CFStringGetTypeID())
			CFStringGetCString((CFStringRef)m, model, modelLen, kCFStringEncodingUTF8);
		else if (CFGetTypeID(m) == CFDataGetTypeID()) {
			CFIndex len = CFDataGetLength((CFDataRef)m);
			if (len >= modelLen) len = modelLen - 1;
			CFDataGetBytes((CFDataRef)m, CFRangeMake(0, len), (UInt8 *)model);
			model[len] = 0;
		}
		CFRelease(m);
	}
	IOObjectRelease(svc);
	return 0;
}
*/
import "C"

import (
	"strings"
	"unsafe"
)

func readTicks() (ticks, bool) {
	var u, s, i, n C.ulonglong
	if C.cpu_ticks(&u, &s, &i, &n) != 0 {
		return ticks{}, false
	}
	return ticks{user: uint64(u + n), sys: uint64(s), idle: uint64(i)}, true
}

func readMemory() Memory {
	var internal, purgeable, wired, compressed, ps C.ulonglong
	m := Memory{Total: uint64(C.mem_total())}
	if C.vm_pages(&internal, &purgeable, &wired, &compressed, &ps) == 0 {
		app := uint64(internal) - min(uint64(internal), uint64(purgeable))
		m.App = app * uint64(ps)
		m.Wired = uint64(wired) * uint64(ps)
		m.Compressed = uint64(compressed) * uint64(ps)
	}
	m.Used = m.App + m.Wired + m.Compressed
	m.Swap = uint64(C.swap_used())
	return m
}

// newGPUReader reads the GPU's name and core count once, then only its
// utilization. Like the tick counters, its cache belongs to one reader.
func newGPUReader() func() GPU {
	var static GPU
	known := false
	return func() GPU {
		if !known {
			var cores C.int
			buf := make([]byte, 128)
			if C.gpu_static(&cores, (*C.char)(unsafe.Pointer(&buf[0])), C.int(len(buf))) == 0 {
				static.Cores = int(cores)
				static.Model = strings.TrimRight(string(buf), "\x00")
				known = true
			}
		}
		var util C.int
		if C.gpu_util(&util) != 0 {
			return GPU{Usage: -1}
		}
		g := static
		g.Usage = float64(util)
		return g
	}
}
