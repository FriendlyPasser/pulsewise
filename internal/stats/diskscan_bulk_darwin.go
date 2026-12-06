package stats

/*
#include <sys/attr.h>
#include <sys/vnode.h>
#include <sys/stat.h>
#include <unistd.h>

enum {
	bulk_common = ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_ERROR | ATTR_CMN_NAME |
	              ATTR_CMN_OBJTYPE | ATTR_CMN_FLAGS,
	bulk_file = ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE |
	            ATTR_FILE_DATALENGTH | ATTR_FILE_DATAALLOCSIZE,
};

static int scan_dir_bulk(int fd, void *buf, size_t size) {
	struct attrlist attrs = {
		.bitmapcount = ATTR_BIT_MAP_COUNT,
		.commonattr = bulk_common,
		.fileattr = bulk_file,
	};
	return getattrlistbulk(fd, &attrs, buf, size, FSOPT_PACK_INVAL_ATTRS);
}
*/
import "C"

import (
	"bytes"
	"context"
	"encoding/binary"
	"os"
	"slices"
	"strings"
	"syscall"
	"unsafe"
)

const (
	bulkCommonSize = 44
	bulkFileSize   = 72
)

func isAPFS(root string) bool {
	var fs syscall.Statfs_t
	return syscall.Statfs(root, &fs) == nil && [5]int8(fs.Fstypename[:5]) == [5]int8{'a', 'p', 'f', 's', 0}
}

func newScanDirReader(root string) func(context.Context, string) (scanDirectory, error) {
	if !isAPFS(root) {
		return readLegacyScanDirectory
	}
	var buf []byte
	var entries []bulkScanEntry
	return func(ctx context.Context, dir string) (scanDirectory, error) {
		if buf == nil {
			buf = make([]byte, 64*1024)
		}
		clear(entries)
		var ok bool
		entries, ok = readBulkScanDirectory(ctx, dir, buf, entries[:0])
		if !ok {
			if err := ctx.Err(); err != nil {
				return scanDirectory{}, err
			}
			return readLegacyScanDirectory(ctx, dir)
		}
		return scanDirectory{bulk: entries}, nil
	}
}

func readBulkScanDirectory(ctx context.Context, dir string, buf []byte, entries []bulkScanEntry) ([]bulkScanEntry, bool) {
	fd, err := syscall.Open(dir, syscall.O_RDONLY|syscall.O_DIRECTORY|syscall.O_CLOEXEC, 0)
	if err != nil {
		return entries, false
	}
	defer syscall.Close(fd)
	for ctx.Err() == nil {
		n := int(C.scan_dir_bulk(C.int(fd), unsafe.Pointer(&buf[0]), C.size_t(len(buf))))
		if n < 0 {
			return entries, false
		}
		if n == 0 {
			slices.SortFunc(entries, func(a, b bulkScanEntry) int { return strings.Compare(a.name, b.name) })
			return entries, true
		}
		records := buf
		for range n {
			if len(records) < 4 {
				return entries, false
			}
			size := int(binary.NativeEndian.Uint32(records))
			if size < bulkCommonSize || size > len(records) {
				return entries, false
			}
			entry, ok := decodeBulkScanEntry(records[:size])
			if !ok {
				return entries, false
			}
			entries = append(entries, entry)
			records = records[size:]
		}
	}
	return entries, false
}

func decodeBulkScanEntry(record []byte) (bulkScanEntry, bool) {
	// The packed ABI uses four-byte alignment even for its 64-bit fields.
	order := binary.NativeEndian
	common := order.Uint32(record[4:8])
	file := order.Uint32(record[16:20])
	if common&C.bulk_common != C.bulk_common || order.Uint32(record[24:28]) != 0 {
		return bulkScanEntry{}, false
	}
	nameAt := 28 + int(int32(order.Uint32(record[28:32])))
	nameLen := int(order.Uint32(record[32:36]))
	if nameAt < bulkCommonSize || nameAt > len(record) || nameLen < 2 || nameLen > len(record)-nameAt {
		return bulkScanEntry{}, false
	}
	name := record[nameAt : nameAt+nameLen-1]
	if record[nameAt+nameLen-1] != 0 || bytes.IndexByte(name, 0) >= 0 || bytes.IndexByte(name, '/') >= 0 ||
		bytes.Equal(name, []byte(".")) || bytes.Equal(name, []byte("..")) {
		return bulkScanEntry{}, false
	}
	entry := bulkScanEntry{name: string(name)}
	switch order.Uint32(record[36:40]) {
	case C.VDIR:
		entry.mode = os.ModeDir
	case C.VLNK:
		entry.mode = os.ModeSymlink
	case C.VREG:
		if nameAt < bulkFileSize || file&C.bulk_file != C.bulk_file {
			return entry, true
		}
		allocated := order.Uint64(record[48:56])
		logical := order.Uint64(record[56:64])
		dataAllocated := order.Uint64(record[64:72])
		// Keep lstat for hard links, special allocation semantics and files
		// whose filesystem didn't return every required attribute.
		if order.Uint32(record[44:48]) == 1 &&
			order.Uint32(record[40:44])&(C.UF_COMPRESSED|C.SF_FIRMLINK) == 0 &&
			allocated == dataAllocated && allocated%512 == 0 &&
			int64(allocated) >= 0 && int64(logical) >= 0 {
			entry.singleLink = true
			entry.allocated = allocated
			entry.logical = logical
		}
	case C.VBLK, C.VCHR, C.VSOCK, C.VFIFO:
		entry.mode = os.ModeIrregular
	default:
		return bulkScanEntry{}, false
	}
	return entry, true
}
