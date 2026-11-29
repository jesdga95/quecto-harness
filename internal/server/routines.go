package server

import (
	"context"
	"errors"
	"net/http"
	"path/filepath"

	"github.com/jesdga95/quecto-harness/internal/agent"
	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/routines"
)

// StartRoutines attaches the calendar after the listener and both directory
// locks are owned by this server. Cancellation stops further admissions.
func (s *Server) StartRoutines(parent context.Context) func() {
	ctx, cancel := context.WithCancel(parent)
	s.calendar = routines.Open(ctx, s.cfg.Paths().Home, s.engine, s.checkRoutine)
	s.engine.SetCalendar(s.calendar)
	done := make(chan struct{})
	go func() {
		defer close(done)
		s.calendar.Serve()
	}()
	return func() {
		cancel()
		<-done
		s.calendar.WaitAdmissions()
	}
}

func (s *Server) checkRoutine(d routines.Definition) error {
	real, err := config.ResolveProject(d.Project)
	if err != nil {
		return err
	}
	if real != d.Project || !s.cfg.HasProject(real) {
		return errors.New("Choose a registered project folder")
	}
	for _, dir := range []string{s.cfg.Paths().Home, s.cfg.Paths().Sessions} {
		root, err := filepath.EvalSymlinks(dir)
		if err != nil {
			return err
		}
		if routines.Contains(root, real) {
			return errors.New("Choose a project outside the state directory")
		}
	}
	if d.Agent != "" {
		return errors.New("Routines use the active agent")
	}
	return nil
}

func (s *Server) routineRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/routines", s.getRoutines)
	mux.HandleFunc("GET /api/routines/preview", s.previewRoutine)
	mux.HandleFunc("POST /api/routines", s.editRoutine)
	mux.HandleFunc("PATCH /api/routines/{id}", s.editRoutine)
	mux.HandleFunc("DELETE /api/routines/{id}", s.deleteRoutine)
	mux.HandleFunc("POST /api/routines/{id}/runs", s.runRoutine)
	mux.HandleFunc("GET /api/routines/{id}/runs", s.routineHistory)
	mux.HandleFunc("PUT /api/routine-runs/{id}/read", s.readRoutine)
}

func (s *Server) routineLink(run *routines.Run) {
	if run.SessionID != "" && s.store.Missing(run.SessionID) {
		run.SessionID = ""
		run.SessionDeleted = true
	}
}

func (s *Server) routineSnapshot() routines.Snapshot {
	snap := s.calendar.Snapshot()
	for i := range snap.Runs {
		s.routineLink(&snap.Runs[i])
	}
	return snap
}

func (s *Server) preserveRoutineResult(id string) error {
	if s.calendar == nil {
		return nil
	}
	err := s.calendar.BeforeSessionDelete(id)
	if errors.Is(err, routines.ErrBusy) {
		return agent.ErrBusy
	}
	return err
}

func (s *Server) getRoutines(w http.ResponseWriter, r *http.Request) {
	if s.calendar == nil {
		writeError(w, 503, "Routine calendar is unavailable")
		return
	}
	writeJSON(w, 200, s.routineSnapshot())
}

func (s *Server) previewRoutine(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	next, zone, err := s.calendar.PreviewInZone(q.Get("id"), q.Get("schedule"), q.Get("timeZone"))
	if err != nil {
		routineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"next": next, "zone": zone})
}

func routineError(w http.ResponseWriter, err error) {
	code := http.StatusInternalServerError
	var input routines.InputError
	switch {
	case errors.Is(err, routines.ErrOnceElapsed):
		writeJSON(w, http.StatusConflict, map[string]string{"error": err.Error(), "code": "once_elapsed"})
		return
	case errors.As(err, &input):
		code = http.StatusBadRequest
	case errors.Is(err, routines.ErrMissing):
		code = http.StatusNotFound
	case errors.Is(err, routines.ErrClosed):
		code = http.StatusServiceUnavailable
	}
	writeError(w, code, err.Error())
}

func (s *Server) editRoutine(w http.ResponseWriter, r *http.Request) {
	var edit routines.Edit
	if !readJSON(w, r, &edit) {
		return
	}
	d, err := s.calendar.Edit(r.PathValue("id"), edit)
	if err != nil {
		routineError(w, err)
		return
	}
	status := http.StatusOK
	if r.Method == http.MethodPost {
		status = http.StatusCreated
	}
	writeJSON(w, status, d)
}

func (s *Server) deleteRoutine(w http.ResponseWriter, r *http.Request) {
	if err := s.calendar.Delete(r.PathValue("id")); err != nil {
		routineError(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (s *Server) runRoutine(w http.ResponseWriter, r *http.Request) {
	run, err := s.calendar.Manual(r.PathValue("id"), r.Header.Get("Idempotency-Key"))
	run.Key, run.Reserved = "", ""
	s.routineLink(&run)
	if errors.Is(err, routines.ErrBusy) {
		writeJSON(w, 409, map[string]any{"error": err.Error(), "run": run})
		return
	}
	if err != nil {
		routineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, run)
}

func (s *Server) routineHistory(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	snap := s.routineSnapshot()
	runs := []routines.Run{}
	for _, run := range snap.Runs {
		if run.RoutineID == id {
			runs = append(runs, run)
		}
	}
	if len(runs) == 0 {
		found := false
		for _, d := range snap.Routines {
			if d.ID == id {
				found = true
				break
			}
		}
		if !found {
			routineError(w, routines.ErrMissing)
			return
		}
	}
	writeJSON(w, 200, map[string]any{"runs": runs})
}

func (s *Server) readRoutine(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Revision int64 `json:"revision"`
	}
	if !readJSON(w, r, &body) {
		return
	}
	if err := s.calendar.Read(r.PathValue("id"), body.Revision); err != nil {
		routineError(w, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}
