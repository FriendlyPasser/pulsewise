//go:build darwin

package stats

/*
#include <errno.h>
#include <string.h>
#include <time.h>
#include <sys/sysctl.h>
#include <sys/socket.h>
#include <net/if.h>
#include <net/if_mib.h>
#include <net/if_types.h>

// ifmd_data is only four-byte aligned on Darwin. Extract its 64-bit
// counters in C for the entire batch rather than crossing cgo per interface.
struct link_sample {
	uint64_t rx, tx;
	uint32_t flags;
	uint8_t kind;
	char name[IFNAMSIZ];
};

static int read_links(struct ifmibdata *buf, struct link_sample *out, int count) {
	int mib[] = { CTL_NET, PF_LINK, NETLINK_GENERIC, IFMIB_IFALLDATA, 0, IFDATA_GENERAL };
	size_t bytes = count * sizeof(*buf);
	if (sysctl(mib, 6, buf, &bytes, NULL, 0) < 0) {
		if (errno != ENOMEM || sysctl(mib, 6, NULL, &bytes, NULL, 0) < 0) return -1;
		int needed = bytes / sizeof(*buf) + 4;
		return needed > count ? needed : -1;
	}
	int n = bytes / sizeof(*buf);
	if (n > count) return n;
	for (int i = 0; i < n; i++) {
		out[i].rx = buf[i].ifmd_data.ifi_ibytes;
		out[i].tx = buf[i].ifmd_data.ifi_obytes;
		out[i].flags = buf[i].ifmd_flags;
		out[i].kind = buf[i].ifmd_data.ifi_type;
		memcpy(out[i].name, buf[i].ifmd_name, IFNAMSIZ);
	}
	return n;
}
*/
import "C"

import (
	"bytes"
	"unsafe"
)

func continuousNow() uint64 {
	return uint64(C.clock_gettime_nsec_np(C.CLOCK_MONOTONIC_RAW))
}

func darwinNetworkHeaderConstants() (up, loopback, pointToPoint uint32, ether uint8) {
	return uint32(C.IFF_UP), uint32(C.IFF_LOOPBACK), uint32(C.IFF_POINTOPOINT), uint8(C.IFT_ETHER)
}

// Each sampler owns its scratch buffers. Grow on hot-plug and reuse on every tick.
func newNetworkReader() func() ([]networkInterface, bool) {
	raw := make([]C.struct_ifmibdata, 32)
	links := make([]C.struct_link_sample, len(raw))
	ifaces := make([]networkInterface, len(raw))
	return func() ([]networkInterface, bool) {
		for range 3 {
			n := int(C.read_links(&raw[0], &links[0], C.int(len(raw))))
			if n > len(raw) {
				raw = make([]C.struct_ifmibdata, n)
				links = make([]C.struct_link_sample, len(raw))
				ifaces = make([]networkInterface, len(raw))
				continue
			}
			if n < 0 {
				return nil, false
			}
			for i := range n {
				row := &links[i]
				name := unsafe.Slice((*byte)(unsafe.Pointer(&row.name[0])), C.IFNAMSIZ)
				if end := bytes.IndexByte(name, 0); end >= 0 {
					name = name[:end]
				}
				label := ifaces[i].name
				if string(name) != label {
					label = string(name)
				}
				ifaces[i] = networkInterface{label, uint8(row.kind), uint32(row.flags), uint64(row.rx), uint64(row.tx)}
			}
			return ifaces[:n], true
		}
		return nil, false
	}
}
