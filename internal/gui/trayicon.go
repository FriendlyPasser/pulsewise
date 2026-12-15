package gui

import (
	"bytes"
	"image"
	"image/png"
	"math"
	"strconv"
	"strings"

	"github.com/FriendlyPasser/pulsewise/internal/panel"
	"github.com/FriendlyPasser/pulsewise/internal/stats"
)

// The menu bar icon shows the selected CPU, GPU, memory and disk metrics.
// Each bar fills from the bottom. The template image uses black with alpha,
// so macOS can tint it for light and dark menu bars.
//
// Wails sizes a tray image to the bar's thickness (22pt), square, so the
// canvas is 22pt at 2x and the icon sits in its middle 16pt, as in the
// design's 28px-tall bar.
const (
	trayCanvas = 44   // px: 22pt at 2x
	trayIcon   = 32.0 // px: 16pt at 2x
	trayUnit   = trayIcon / 14
	trayInset  = (trayCanvas - trayIcon) / 2
	trackAlpha = 0.28 // the track, as #48484E on #1B1B1E reads
)

// trayBars is what the icon draws: each bar's filled height in half pixels
// at 2x, so samples that would not move a pixel compare equal.
type trayBars struct {
	n     int
	level [4]uint8
}

func trayPresentation(s stats.Snapshot, selected trayMetrics, loc panel.Locale) (trayBars, string) {
	msg := messagesForLocale(loc)
	var bars trayBars
	var labels [4]string
	for _, option := range trayOptions {
		if selected&option.metric == 0 {
			continue
		}
		usage, available := option.read(s)
		bars.level[bars.n] = barLevel(usage)
		value := msg.trayUnavailable
		if available {
			value = strconv.FormatFloat(usage, 'f', 0, 64) + "%"
		}
		labels[bars.n] = option.label(loc) + " " + value
		bars.n++
	}
	return bars, strings.Join(labels[:bars.n], msg.traySeparator)
}

func barLevel(usage float64) uint8 {
	units := 12 * clamp(usage, 0, 100) / 100
	// a sliver so an idle bar still shows it is a bar
	units = math.Max(units, 1.2)
	return uint8(math.Round(units * trayUnit * 2))
}

// Only a few levels usually change between ticks. Keep a bounded set of
// read-only template icons on the UI thread. At 44px, skipping compression
// costs at most 512 KiB for 64 frames and avoids a large deflate dictionary.
func newTrayRenderer() func(trayBars) []byte {
	icons := make(map[trayBars][]byte)
	encoder := png.Encoder{CompressionLevel: png.NoCompression, BufferPool: &pngBuffers{}}
	img := image.NewNRGBA(image.Rect(0, 0, trayCanvas, trayCanvas))
	var buf bytes.Buffer
	return func(bars trayBars) []byte {
		if data, ok := icons[bars]; ok {
			return data
		}
		if len(icons) == 64 {
			clear(icons)
		}
		clear(img.Pix)
		drawBars(img, bars)
		buf.Reset()
		_ = encoder.Encode(&buf, img)
		icons[bars] = bytes.Clone(buf.Bytes())
		return icons[bars]
	}
}

type pngBuffers struct{ buffer *png.EncoderBuffer }

func (p *pngBuffers) Get() *png.EncoderBuffer    { return p.buffer }
func (p *pngBuffers) Put(buf *png.EncoderBuffer) { p.buffer = buf }

// drawBars centers one to four bars. Up to three retain the original 3-unit
// width and 1.5-unit gaps; four use narrower bars to fit the same canvas.
func drawBars(img *image.NRGBA, bars trayBars) {
	width, gap := 3.0, 1.5
	if bars.n == 4 {
		width, gap = 2.25, 1
	}
	span := float64(bars.n)*width + float64(bars.n-1)*gap
	start := (14 - span) / 2
	for i, half := range bars.level[:bars.n] {
		x := start + (width+gap)*float64(i)
		level := float64(half) / 2 / trayUnit
		bar(img, x, 1, width, 12, trackAlpha)
		bar(img, x, 13-level, width, level, 1)
	}
}

// bar fills a rounded rect given in the design's 14-unit space, over what
// is there, with antialiased edges.
func bar(img *image.NRGBA, x, y, w, h, alpha float64) {
	r := math.Min(1, math.Min(w, h)/2) * trayUnit
	x0, y0 := trayInset+x*trayUnit, trayInset+y*trayUnit
	x1, y1 := x0+w*trayUnit, y0+h*trayUnit
	cx, cy := (x0+x1)/2, (y0+y1)/2
	hx, hy := (x1-x0)/2-r, (y1-y0)/2-r
	for py := int(y0); py <= int(y1); py++ {
		dy := math.Abs(float64(py)+0.5-cy) - hy
		for px := int(x0); px <= int(x1); px++ {
			dx := math.Abs(float64(px)+0.5-cx) - hx
			// Only the corners require the Euclidean distance.
			distance := math.Max(dx, dy)
			if dx > 0 && dy > 0 {
				distance = math.Sqrt(dx*dx + dy*dy)
			}
			a := clamp(0.5-(distance-r), 0, 1) * alpha
			pixel := &img.Pix[img.PixOffset(px, py)+3]
			old := float64(*pixel) / 255
			*pixel = uint8(math.Round((a + old*(1-a)) * 255))
		}
	}
}

func clamp(v, lo, hi float64) float64 { return math.Max(lo, math.Min(hi, v)) }
