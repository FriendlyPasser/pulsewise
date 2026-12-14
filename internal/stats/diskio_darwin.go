package stats

/*
#include <libproc.h>
#include <mach/mach_time.h>
#include <unistd.h>
#include <sys/proc_info.h>

struct io_sample {
	uint64_t start, read, written;
	pid_t pid;
};

// Filter by the effective user before requesting rusage. Keep the hot loop
// in C so a background poll crosses the cgo boundary just once.
static int read_io(pid_t *pids, struct io_sample *out, int capacity) {
	int bytes = proc_listpids(PROC_UID_ONLY, geteuid(), pids, capacity * sizeof(*pids));
	if (bytes <= 0) return 0;
	int count = bytes / sizeof(*pids);
	if (count >= capacity) return -1;
	int n = 0;
	for (int i = 0; i < count; i++) {
		struct rusage_info_v4 ru;
		if (pids[i] <= 0 || proc_pid_rusage(pids[i], RUSAGE_INFO_V4, (rusage_info_t *)&ru)) continue;
		out[n++] = (struct io_sample){ru.ri_proc_start_abstime, ru.ri_diskio_bytesread,
			ru.ri_diskio_byteswritten, pids[i]};
	}
	return n;
}
*/
import "C"

// Reuse all three buffers across polls. mach_absolute_time shares the time
// base of ri_proc_start_abstime, unlike the sleep-aware clock used for rates.
func newIOReader() func() ([]ioCounter, uint64) {
	pids := make([]C.pid_t, 512)
	buf := make([]C.struct_io_sample, len(pids))
	rows := make([]ioCounter, len(pids))
	return func() ([]ioCounter, uint64) {
		for {
			n := int(C.read_io(&pids[0], &buf[0], C.int(len(pids))))
			if n < 0 {
				pids = make([]C.pid_t, 2*len(pids))
				buf = make([]C.struct_io_sample, len(pids))
				rows = make([]ioCounter, len(pids))
				continue
			}
			for i, r := range buf[:n] {
				rows[i] = ioCounter{int(r.pid), uint64(r.start), ioBytes{uint64(r.read), uint64(r.written)}}
			}
			return rows[:n], uint64(C.mach_absolute_time())
		}
	}
}
