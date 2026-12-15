// Command quecto-harness serves a local coding agent that talks to a model
// server you host. It is one binary with the web UI compiled in.
package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"log"
	"net"
	"net/http"
	neturl "net/url"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"time"

	"github.com/jesdga95/quecto-harness/internal/agent"
	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/llm"
	// Each protocol registers itself with llm when this package loads.
	_ "github.com/jesdga95/quecto-harness/internal/llm/backend"
	"github.com/jesdga95/quecto-harness/internal/mcp"
	"github.com/jesdga95/quecto-harness/internal/perms"
	"github.com/jesdga95/quecto-harness/internal/routines"
	"github.com/jesdga95/quecto-harness/internal/search"
	"github.com/jesdga95/quecto-harness/internal/server"
	"github.com/jesdga95/quecto-harness/internal/service"
	"github.com/jesdga95/quecto-harness/internal/store"
	"github.com/jesdga95/quecto-harness/internal/tui"
)

// version, commit and date are set with -ldflags at build time.
var (
	version = "0.1.0"
	commit  = "none"
	date    = "unknown"
)

// aliasArgv makes the quecto name open the TUI. The folder argument comes
// through untouched and names the project to work in.
func aliasArgv(argv []string, name string) []string {
	if name != "quecto" {
		return argv
	}
	out := append([]string{"tui"}, argv...)
	for _, a := range argv {
		if !strings.HasPrefix(a, "-") {
			return out
		}
	}
	return append(out, ".") // bare quecto works in the folder it was run in
}

func main() {
	log.SetFlags(log.LstdFlags)
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "Quecto-harness: "+err.Error())
		os.Exit(1)
	}
}

func run(argv []string) error {
	argv = aliasArgv(argv, filepath.Base(os.Args[0]))
	if len(argv) > 0 && !strings.HasPrefix(argv[0], "-") {
		switch argv[0] {
		case "version":
			fmt.Printf("quecto-harness %s (%s, built %s, %s)\n", version, commit, date, runtime.Version())
			return nil
		case "open":
			return openSaved(argv[1:])
		case "tui":
			return tuiCmd(argv[1:])
		case "service":
			return serviceCmd(argv[1:])
		default:
			return fmt.Errorf("No command %q: try serve, open, tui, service or version", argv[0])
		}
	}
	return serve(argv)
}

type flags struct {
	listen string
	noOpen bool
	home   string
}

func parseFlags(name string, argv []string) (flags, error) {
	var f flags
	fs := flag.NewFlagSet(name, flag.ContinueOnError)
	fs.StringVar(&f.listen, "listen", "", "Host:port to bind, overriding config.json for this process")
	fs.BoolVar(&f.noOpen, "no-open", false, "Do not open a browser after binding")
	fs.StringVar(&f.home, "home", os.Getenv("QUECTO_HARNESS_HOME"), "State directory, default ~/.quecto-harness")
	fs.Usage = func() {
		fmt.Fprint(fs.Output(), usage)
		fs.PrintDefaults()
	}
	if err := fs.Parse(argv); err != nil {
		return f, err
	}
	return f, nil
}

const usage = `quecto-harness: A local coding agent that talks to a model server you host.

Usage:
  quecto-harness [flags]                  Serve
  quecto-harness open                     Open the browser at the saved URL
  quecto-harness tui [flags]              Operate the running harness in this terminal
  quecto-harness service install [flags]  Write and load the OS unit
  quecto-harness service uninstall        Unload and remove the OS unit
  quecto-harness service status           Report unit presence, run state, URL
  quecto-harness version                  Print version, commit, Go version

Flags:
`

func paths(home string) (config.Paths, error) {
	if home != "" {
		return config.DiscoverPathsIn(home), nil
	}
	return config.DiscoverPaths()
}

func serve(argv []string) error {
	f, err := parseFlags("quecto-harness", argv)
	if err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return nil
		}
		return err
	}
	p, err := paths(f.home)
	if err != nil {
		return err
	}
	if err := p.EnsureDirs(); err != nil {
		return err
	}
	// The state has one owner for the life of the process, taken before any
	// store is read, so no two servers write or sweep the same folders.
	release, err := config.LockState(p.Home)
	if err != nil {
		return err
	}
	defer release()
	releaseSessions, err := config.LockSessions(p.Sessions)
	if err != nil {
		return err
	}
	defer releaseSessions()
	cfg, err := config.Open(p)
	if err != nil {
		return err
	}
	for _, note := range cfg.Notes() {
		fmt.Fprintln(os.Stderr, "Config.json: "+note)
	}

	sessions, err := store.Open(p.Sessions)
	if err != nil {
		return err
	}
	blobs, err := store.OpenFiles(p.Files)
	if err != nil {
		return err
	}
	pastes, err := store.OpenUploads(p.Uploads)
	if err != nil {
		return err
	}
	token, err := loadToken(p.Token)
	if err != nil {
		return err
	}

	listen := cfg.Config().Listen
	if f.listen != "" {
		listen = f.listen
	}
	ln, err := net.Listen("tcp", listen)
	if err != nil {
		return fmt.Errorf("Listen on %s: %s: another process may be using the port, pass --listen to choose another", listen, err)
	}
	defer ln.Close()
	if !isLoopback(listen) {
		fmt.Fprintf(os.Stderr, "Listening on %s: the session token is the only access control, bind to 127.0.0.1 unless you meant this\n", listen)
	}

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	pool := llm.NewPool()
	searches := search.NewProviders()
	hub := server.NewHub()
	broker := perms.New(cfg, func(sessionID string, r perms.Request) {
		hub.Publish(sessionID, agent.PermissionEvent(r))
	})
	engine := agent.NewEngine(ctx, cfg, sessions, blobs, agent.Clients{Pool: pool}, searches, broker, hub)
	// No server starts here: each starts the first time a turn offers it.
	servers := mcp.NewManager(filepath.Join(p.Home, "mcp"), p.Log, version)
	servers.Configure(cfg.MCP())
	engine.SetMCP(servers)
	srv := server.New(cfg, sessions, blobs, pastes, engine, broker, pool, searches, hub, token, listen, version)

	schedule, err := routines.Open(p.Routines)
	if err != nil {
		return err
	}
	engine.SetRoutines(schedule)
	srv.SetRoutines(schedule)
	go schedule.Watch(ctx, engine)

	go srv.Detect(ctx)

	url := "http://" + displayHost(listen) + "/?token=" + token
	if err := config.WriteAtomic(p.URL, []byte(url+"\n"), 0o600); err != nil {
		return err
	}
	fmt.Println(url)
	if !f.noOpen {
		if err := OpenBrowser(url); err != nil {
			fmt.Fprintln(os.Stderr, err.Error())
		}
	}

	httpSrv := &http.Server{Handler: srv.Handler()}
	errc := make(chan error, 1)
	go func() { errc <- httpSrv.Serve(ln) }()

	select {
	case err := <-errc:
		if err != nil && !errors.Is(err, http.ErrServerClosed) {
			return err
		}
	case <-ctx.Done():
	}

	stop()
	broker.CancelAll()
	engine.Wait(3 * time.Second)
	servers.Close()
	shutdownCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	httpSrv.Shutdown(shutdownCtx)
	if err := os.Remove(p.URL); err != nil && !errors.Is(err, os.ErrNotExist) {
		log.Printf("Remove %s: %v", p.URL, err)
	}
	return nil
}

// loadToken reuses the token on disk so a tab left open across a restart keeps
// working. Deleting the file is the only way to rotate it.
func loadToken(path string) (string, error) {
	if raw, err := os.ReadFile(path); err == nil {
		if t := strings.TrimSpace(string(raw)); t != "" {
			return t, nil
		}
	}
	b := make([]byte, 32)
	if _, err := rand.Read(b); err != nil {
		return "", fmt.Errorf("Generate a session token: %w", err)
	}
	token := base64.RawURLEncoding.EncodeToString(b)
	if err := config.WriteAtomic(path, []byte(token+"\n"), 0o600); err != nil {
		return "", err
	}
	return token, nil
}

func isLoopback(listen string) bool {
	host, _, err := net.SplitHostPort(listen)
	if err != nil {
		return false
	}
	if host == "" || host == "localhost" {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}

// displayHost turns a wildcard bind into an address a browser can open.
func displayHost(listen string) string {
	host, port, err := net.SplitHostPort(listen)
	if err != nil {
		return listen
	}
	if host == "" || host == "0.0.0.0" || host == "::" {
		return "127.0.0.1:" + port
	}
	return net.JoinHostPort(host, port)
}

// OpenBrowser starts the platform opener and never waits on it.
func OpenBrowser(url string) error {
	name := "xdg-open"
	if runtime.GOOS == "darwin" {
		name = "open"
	}
	cmd := exec.Command(name, url)
	devnull, err := os.OpenFile(os.DevNull, os.O_RDWR, 0)
	if err == nil {
		cmd.Stdout, cmd.Stderr = devnull, devnull
	}
	if err := cmd.Start(); err != nil {
		return fmt.Errorf("Open a browser: %s not found: visit %s yourself", name, url)
	}
	go cmd.Wait()
	return nil
}

// tuiCmd operates a harness already listening on this machine. It reads the
// saved URL for the address and the state token for the bearer header.
func tuiCmd(argv []string) error {
	fs := flag.NewFlagSet("quecto-harness tui", flag.ContinueOnError)
	home := fs.String("home", os.Getenv("QUECTO_HARNESS_HOME"), "State directory, default ~/.quecto-harness")
	session := fs.String("session", "", "Session id to open, default the newest")
	fs.Usage = func() {
		fmt.Fprint(fs.Output(), "Usage: quecto-harness tui [--home dir] [--session id] [folder]\n\n")
		fmt.Fprint(fs.Output(), "The optional folder is the project to work in and defaults to the first one.\n\n")
		fs.PrintDefaults()
	}
	if err := fs.Parse(argv); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return nil
		}
		return err
	}
	var p config.Paths
	if *home != "" {
		p = config.DiscoverPathsIn(*home)
	} else {
		var err error
		if p, err = config.DiscoverPaths(); err != nil {
			return err
		}
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	base, token, err := ensureHarnessRunning(ctx, p)
	if err != nil {
		return err
	}
	var project string
	if dir := fs.Arg(0); dir != "" {
		abs, err := filepath.Abs(dir)
		if err != nil {
			return fmt.Errorf("Read the folder %s: %w", dir, err)
		}
		if real, err := filepath.EvalSymlinks(abs); err == nil {
			abs = real
		}
		project, err = addProject(ctx, base, token, abs)
		if err != nil {
			return err
		}
	}
	return tui.Run(ctx, tui.Options{
		Base:      base,
		Token:     token,
		Session:   *session,
		Project:   project,
		ThemeFile: filepath.Join(p.Home, "tui-theme"),
	})
}

// readRunningHarness returns the saved base URL and token when a harness server
// is currently listening at that address.
func readRunningHarness(p config.Paths) (base, token string, ok bool) {
	rawURL, err := os.ReadFile(p.URL)
	if err != nil {
		return "", "", false
	}
	u, err := neturl.Parse(strings.TrimSpace(string(rawURL)))
	if err != nil || u.Host == "" || u.Scheme == "" {
		return "", "", false
	}
	rawTok, err := os.ReadFile(p.Token)
	if err != nil {
		return "", "", false
	}
	tok := strings.TrimSpace(string(rawTok))
	if tok == "" {
		return "", "", false
	}
	if !probeHost(u.Host) {
		return "", "", false
	}
	return u.Scheme + "://" + u.Host, tok, true
}

func probeHost(host string) bool {
	conn, err := net.DialTimeout("tcp", host, 300*time.Millisecond)
	if err != nil {
		return false
	}
	conn.Close()
	return true
}

// daemonCommand builds the background server invocation. Args[0] is always
// "quecto-harness" so launching from a "quecto" symlink never loops into tui.
func daemonCommand(exe, home string) *exec.Cmd {
	args := []string{"--no-open"}
	if home != "" {
		args = append(args, "--home", home)
	}
	cmd := exec.Command(exe, args...)
	cmd.Args[0] = "quecto-harness"
	detachProc(cmd)
	return cmd
}

// ensureHarnessRunning connects to an existing harness or starts one in the
// background when none is listening (including after a stale url file).
func ensureHarnessRunning(ctx context.Context, p config.Paths) (string, string, error) {
	if base, tok, ok := readRunningHarness(p); ok {
		return base, tok, nil
	}
	// Remove a stale URL file from an earlier unclean shutdown before spawning
	// so we wait strictly for the new process's own URL.
	_ = os.Remove(p.URL)
	if err := p.EnsureDirs(); err != nil {
		return "", "", err
	}
	exe, err := os.Executable()
	if err != nil {
		return "", "", fmt.Errorf("Locate the quecto-harness binary: %w", err)
	}
	if real, err := filepath.EvalSymlinks(exe); err == nil {
		exe = real
	}
	cmd := daemonCommand(exe, p.Home)
	outLog, err := os.OpenFile(filepath.Join(p.Log, "harness.log"), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err == nil {
		defer outLog.Close()
		cmd.Stdout = outLog
	}
	errLog, err := os.OpenFile(filepath.Join(p.Log, "harness.err"), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err == nil {
		defer errLog.Close()
		cmd.Stderr = errLog
	}
	if err := cmd.Start(); err != nil {
		return "", "", fmt.Errorf("Start the harness in the background: %w", err)
	}
	_ = cmd.Process.Release()

	deadline := time.Now().Add(6 * time.Second)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return "", "", ctx.Err()
		}
		if base, tok, ok := readRunningHarness(p); ok {
			return base, tok, nil
		}
		time.Sleep(100 * time.Millisecond)
	}
	return "", "", fmt.Errorf("Started the harness in the background, but it did not answer in time: check %s/harness.err", p.Log)
}

// addProject puts a folder on the project list and reports the path the server
// stored. A folder already on the list is fine, since the goal is to work there.
func addProject(ctx context.Context, base, token, dir string) (string, error) {
	body, _ := json.Marshal(map[string]string{"path": dir})
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, base+"/api/projects", bytes.NewReader(body))
	if err != nil {
		return "", err
	}
	req.Header.Set("Authorization", "Bearer "+token)
	req.Header.Set("Content-Type", "application/json")
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		return "", fmt.Errorf("Add the folder %s: %w", dir, err)
	}
	defer res.Body.Close()
	switch res.StatusCode {
	case http.StatusOK, http.StatusConflict:
	case http.StatusBadRequest:
		var e struct {
			Error string `json:"error"`
		}
		json.NewDecoder(res.Body).Decode(&e)
		return "", fmt.Errorf("%s", e.Error)
	default:
		return "", fmt.Errorf("Add the folder %s: the server said %s", dir, res.Status)
	}
	var out struct {
		Projects []string `json:"projects"`
	}
	json.NewDecoder(res.Body).Decode(&out)
	for _, q := range out.Projects {
		if q == dir || filepath.Clean(q) == filepath.Clean(dir) {
			return q, nil
		}
	}
	return dir, nil
}

func openSaved(argv []string) error {
	f, err := parseFlags("quecto-harness open", argv)
	if err != nil {
		return err
	}
	p, err := paths(f.home)
	if err != nil {
		return err
	}
	raw, err := os.ReadFile(p.URL)
	if err != nil {
		return fmt.Errorf("No saved URL at %s: start quecto-harness first, or check service status", p.URL)
	}
	return OpenBrowser(strings.TrimSpace(string(raw)))
}

func serviceCmd(argv []string) error {
	if len(argv) == 0 {
		return errors.New("Service needs a subcommand: install, uninstall or status")
	}
	sub, rest := argv[0], argv[1:]
	f, err := parseFlags("quecto-harness service "+sub, rest)
	if err != nil {
		return err
	}
	p, err := paths(f.home)
	if err != nil {
		return err
	}
	switch sub {
	case "install":
		if err := p.EnsureDirs(); err != nil {
			return err
		}
		spec, err := service.NewSpec(p.Home, f.listen)
		if err != nil {
			return err
		}
		if err := service.Install(spec); err != nil {
			return err
		}
		if runtime.GOOS == "linux" {
			fmt.Println("If you want this running without a login session: loginctl enable-linger $USER")
		}
		deadline := time.Now().Add(5 * time.Second)
		for time.Now().Before(deadline) {
			if raw, err := os.ReadFile(p.URL); err == nil {
				fmt.Printf("Installed and running, open %s\n", strings.TrimSpace(string(raw)))
				return nil
			}
			time.Sleep(200 * time.Millisecond)
		}
		fmt.Printf("Installed, but no URL appeared: check %s/harness.err\n", p.Log)
		return nil
	case "uninstall":
		if err := service.Uninstall(p.Home); err != nil {
			return err
		}
		fmt.Printf("Removed the unit. Config, token and sessions are still in %s\n", p.Home)
		return nil
	case "status":
		st, err := service.Report(p.Home)
		if err != nil {
			return err
		}
		fmt.Printf("Unit      %s\n", st.Unit)
		state := "Not installed"
		switch {
		case st.Running:
			state = "Running"
			if st.Detail != "" {
				state = "Running (" + st.Detail + ")"
			}
		case st.Installed:
			state = "Installed, not running"
		}
		fmt.Printf("State     %s\n", state)
		fmt.Printf("URL       %s\n", st.URL)
		fmt.Printf("Token     %s (delete to rotate)\n", p.Token)
		fmt.Printf("Logs      %s/harness.log\n", p.Log)
		switch {
		case st.Running:
			os.Exit(0)
		case st.Installed:
			os.Exit(3)
		default:
			os.Exit(4)
		}
		return nil
	}
	return fmt.Errorf("No service subcommand %q: try install, uninstall or status", sub)
}
