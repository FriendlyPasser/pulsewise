//go:build darwin && cgo

package gui

/*
#cgo CFLAGS: -x objective-c
#cgo LDFLAGS: -framework AppKit

#import <AppKit/AppKit.h>
#include <stdint.h>

extern void pulsewiseMotionChanged(uintptr_t handle);

static int pulsewiseReduceMotion(void) {
	return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
}

static void *pulsewiseWatchMotion(uintptr_t handle) {
	return [NSWorkspace.sharedWorkspace.notificationCenter
		addObserverForName:NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification
		object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *notification) {
			pulsewiseMotionChanged(handle);
		}];
}

static void pulsewiseUnwatchMotion(void *observer) {
	[NSWorkspace.sharedWorkspace.notificationCenter removeObserver:(id)observer];
}
*/
import "C"

import (
	"runtime/cgo"
	"strconv"

	"github.com/wailsapp/wails/v3/pkg/application"
	"github.com/wailsapp/wails/v3/pkg/events"
)

func watchReducedMotion(window *application.WebviewWindow) func() {
	// An existing WKWebView may not refresh prefers-reduced-motion after a system setting change.
	send := func() {
		reduce := strconv.FormatBool(C.pulsewiseReduceMotion() != 0)
		window.ExecJS("window.dispatchEvent(new CustomEvent('pulsewise:reduced-motion', {detail:" + reduce + "}))")
	}
	window.OnWindowEvent(events.Mac.WebViewDidFinishNavigation, func(*application.WindowEvent) { send() })
	handle := cgo.NewHandle(send)
	observer := C.pulsewiseWatchMotion(C.uintptr_t(handle))
	return func() {
		C.pulsewiseUnwatchMotion(observer)
		handle.Delete()
	}
}

//export pulsewiseMotionChanged
func pulsewiseMotionChanged(handle C.uintptr_t) {
	cgo.Handle(handle).Value().(func())()
}
