//go:build !darwin || !cgo

package gui

import "errors"

func moveToTrash(string) error {
	return errors.New("move to Trash is not supported on this platform")
}
