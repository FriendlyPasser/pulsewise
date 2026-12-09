//go:build !darwin || !cgo

package gui

import "github.com/wailsapp/wails/v3/pkg/application"

func watchReducedMotion(*application.WebviewWindow) func() { return func() {} }
