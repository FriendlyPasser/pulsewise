//go:build darwin && cgo

package gui

/*
#cgo CFLAGS: -mmacosx-version-min=10.13 -x objective-c
#cgo LDFLAGS: -framework Foundation

#import <Foundation/Foundation.h>
#include <stdlib.h>
#include <string.h>

static int pulsewiseMoveToTrash(const char *path, char **errOut) {
	@autoreleasepool {
		NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
		NSError *err = nil;
		if ([[NSFileManager defaultManager] trashItemAtURL:url resultingItemURL:nil error:&err]) {
			return 0;
		}
		if (err != nil && errOut != NULL) {
			const char *desc = err.localizedDescription.UTF8String;
			if (desc != NULL) {
				*errOut = strdup(desc);
			}
		}
		return -1;
	}
}
*/
import "C"

import (
	"errors"
	"unsafe"
)

func moveToTrash(path string) error {
	cPath := C.CString(path)
	defer C.free(unsafe.Pointer(cPath))
	var cErr *C.char
	rc := C.pulsewiseMoveToTrash(cPath, &cErr)
	if cErr != nil {
		defer C.free(unsafe.Pointer(cErr))
	}
	if rc == 0 {
		return nil
	}
	if cErr != nil {
		return errors.New(C.GoString(cErr))
	}
	return errors.New("move to Trash failed")
}
