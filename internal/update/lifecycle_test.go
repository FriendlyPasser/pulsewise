package update

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
)

type feedTransport func(*http.Request) (*http.Response, error)

func (f feedTransport) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

// countFeed stands in for the feed and counts the requests made to it.
func countFeed(t *testing.T) *atomic.Int32 {
	var checks atomic.Int32
	previousClient := client
	client = &http.Client{Transport: feedTransport(func(*http.Request) (*http.Response, error) {
		checks.Add(1)
		return &http.Response{
			StatusCode: http.StatusOK,
			Body:       io.NopCloser(strings.NewReader(`{"version":"0.1.0"}`)),
		}, nil
	})}
	t.Cleanup(func() { client = previousClient })
	return &checks
}

func TestAutomaticChecksEveryInterval(t *testing.T) {
	checks := countFeed(t)
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithCancel(t.Context())
		defer cancel()
		u := &Updater{ctx: ctx, state: Idle, current: "0.1.0"}
		go u.Run()

		assertChecks := func(want int32) {
			t.Helper()
			synctest.Wait()
			if got := checks.Load(); got != want {
				t.Fatalf("feed checks = %d, want %d", got, want)
			}
		}
		time.Sleep(5*time.Second - time.Nanosecond)
		assertChecks(0)
		time.Sleep(time.Nanosecond)
		assertChecks(1)

		// A manual check must not suppress the next automatic one.
		time.Sleep(time.Hour)
		u.Check()
		assertChecks(2)
		time.Sleep(Every - time.Hour - time.Minute)
		assertChecks(2)
		time.Sleep(2 * time.Minute)
		assertChecks(3)

		cancel()
		synctest.Wait()
		time.Sleep(2 * Every)
		assertChecks(3)
	})
}

func TestUpdateEveryOverride(t *testing.T) {
	t.Setenv("PULSEWISE_UPDATE_EVERY", "10m")
	checks := countFeed(t)
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithCancel(t.Context())
		defer cancel()
		u := &Updater{ctx: ctx, state: Idle, current: "0.1.0"}
		go u.Run()
		time.Sleep(5*time.Second + 10*time.Minute)
		synctest.Wait()
		if got := checks.Load(); got != 2 {
			t.Fatalf("feed checks = %d, want 2", got)
		}
	})
}

func TestRunStopsBeforeInitialCheck(t *testing.T) {
	ctx, cancel := context.WithCancel(t.Context())
	u := &Updater{ctx: ctx, state: Idle}
	done := make(chan struct{})
	go func() { defer close(done); u.Run() }()
	cancel()
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("Run ignored application shutdown")
	}
	u.Check()
	if state := u.Status().State; state != Idle {
		t.Fatalf("a check started after shutdown: %s", state)
	}
}

func TestApplicationShutdownCancelsFeedRequest(t *testing.T) {
	started, canceled := make(chan struct{}), make(chan struct{})
	srv := httptest.NewServer(http.HandlerFunc(func(_ http.ResponseWriter, r *http.Request) {
		close(started)
		<-r.Context().Done()
		close(canceled)
	}))
	defer srv.Close()
	t.Setenv("PULSEWISE_UPDATE_FEED", srv.URL)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	u := &Updater{ctx: ctx, state: Idle, current: "0.1.0"}
	u.Check()
	select {
	case <-started:
	case <-time.After(time.Second):
		t.Fatal("the check did not reach the feed")
	}
	cancel()
	select {
	case <-canceled:
	case <-time.After(time.Second):
		t.Fatal("the feed request outlived the application")
	}
	deadline := time.NewTimer(time.Second)
	defer deadline.Stop()
	tick := time.NewTicker(time.Millisecond)
	defer tick.Stop()
	for {
		status := u.Status()
		if status.State == Failed {
			if !strings.Contains(status.Error, "context canceled") {
				t.Fatalf("error = %q", status.Error)
			}
			return
		}
		select {
		case <-deadline.C:
			t.Fatal("the canceled check did not finish")
		case <-tick.C:
		}
	}
}
