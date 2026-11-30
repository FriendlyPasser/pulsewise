package gui

import (
	"bytes"
	"image/png"
	"math/bits"
	"testing"

	"github.com/FriendlyPasser/pulsewise/internal/panel"
	"github.com/FriendlyPasser/pulsewise/internal/stats"
)

func TestTooltipShowsDiskCapacity(t *testing.T) {
	snap := stats.Snapshot{Disk: stats.Disk{Total: 1000, Used: 750, Available: 250}}
	if _, tip := trayPresentation(snap, showDisk, panel.LocaleZhCN); tip != "硬盘 75%" {
		t.Fatalf("zh tooltip = %q", tip)
	}
	if _, tip := trayPresentation(stats.Snapshot{}, showDisk, panel.LocaleZhCN); tip != "硬盘 不可用" {
		t.Fatalf("zh unavailable tooltip = %q", tip)
	}
	if _, tip := trayPresentation(snap, showDisk, panel.LocaleEn); tip != "Disk 75%" {
		t.Fatalf("en tooltip = %q", tip)
	}
	if _, tip := trayPresentation(stats.Snapshot{}, showDisk, panel.LocaleEn); tip != "Disk unavailable" {
		t.Fatalf("en unavailable tooltip = %q", tip)
	}
}

func TestTrayPNG(t *testing.T) {
	snap := stats.Snapshot{CPU: stats.CPU{Usage: 23}, GPU: stats.GPU{Usage: 41}, Memory: stats.Memory{Total: 100, Used: 62}}
	bars, _ := trayPresentation(snap, showCPU|showGPU|showMemory, panel.LocaleEn)
	img, err := png.Decode(bytes.NewReader(trayPNG(bars)))
	if err != nil {
		t.Fatal(err)
	}
	if b := img.Bounds(); b.Dx() != trayCanvas || b.Dy() != trayCanvas {
		t.Fatalf("size %v", b)
	}
	// the CPU bar's track is faint at its top, its fill solid at its foot
	_, _, _, top := img.At(11, 10).RGBA()
	_, _, _, foot := img.At(11, 33).RGBA()
	if top >= foot || foot < 0xf000 {
		t.Fatalf("track %x, fill %x", top, foot)
	}
}

func TestTrayPresentationFollowsSelection(t *testing.T) {
	snap := stats.Snapshot{
		CPU: stats.CPU{Usage: 23}, GPU: stats.GPU{Usage: 41},
		Memory: stats.Memory{Total: 100, Used: 62},
		Disk:   stats.Disk{Total: 100, Used: 80, Available: 20},
	}
	for selected := trayMetrics(1); selected <= showCPU|showGPU|showMemory|showDisk; selected++ {
		bars, _ := trayPresentation(snap, selected, panel.LocaleEn)
		img, err := png.Decode(bytes.NewReader(trayPNG(bars)))
		if err != nil {
			t.Fatal(err)
		}
		tracks, inside := 0, false
		for x := range trayCanvas {
			_, _, _, alpha := img.At(x, 20).RGBA()
			active := alpha > 0x2000
			if active && !inside {
				tracks++
			}
			inside = active
		}
		if want := bits.OnesCount8(uint8(selected)); tracks != want {
			t.Fatalf("selection %v has %d visible bars, want %d", selected, tracks, want)
		}
	}
	if _, tip := trayPresentation(snap, showCPU|showMemory|showDisk, panel.LocaleZhCN); tip != "CPU 23%，内存 62%，硬盘 80%" {
		t.Fatalf("zh selected tooltip = %q", tip)
	}
	if _, tip := trayPresentation(snap, showCPU|showMemory|showDisk, panel.LocaleEn); tip != "CPU 23%, Memory 62%, Disk 80%" {
		t.Fatalf("en selected tooltip = %q", tip)
	}
	snap.GPU.Usage = -1
	if _, tip := trayPresentation(snap, showGPU, panel.LocaleZhCN); tip != "GPU 不可用" {
		t.Fatalf("zh unavailable GPU tooltip = %q", tip)
	}
	if _, tip := trayPresentation(snap, showGPU, panel.LocaleEn); tip != "GPU unavailable" {
		t.Fatalf("en unavailable GPU tooltip = %q", tip)
	}
}

func TestTrayBarsChangeOnlyWhenPixelsWould(t *testing.T) {
	bars := func(cpu float64) trayBars {
		b, _ := trayPresentation(stats.Snapshot{CPU: stats.CPU{Usage: cpu}}, showCPU, panel.LocaleEn)
		return b
	}
	if bars(50) != bars(50) {
		t.Fatal("the same sample must give the same bars")
	}
	// a half pixel at 2x is 0.5 / (12 * trayUnit) of the range, about 1.8%
	if bars(49) != bars(49.5) {
		t.Fatal("a change under half a pixel must not change the bars")
	}
	if bars(49) == bars(55) {
		t.Fatal("a visible change must change the bars")
	}
	if bars(0) != bars(-1) || bars(0) == bars(20) {
		t.Fatal("an idle or unavailable bar must keep its sliver")
	}
	if !bytes.Equal(trayPNG(bars(49)), trayPNG(bars(49.5))) {
		t.Fatal("equal bars must draw the same pixels")
	}
}
