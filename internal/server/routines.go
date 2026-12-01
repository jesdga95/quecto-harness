package server

import (
	"errors"
	"net/http"

	"github.com/jesdga95/quecto-harness/internal/agent"
	"github.com/jesdga95/quecto-harness/internal/routines"
)

// SetRoutines turns the routine routes on.
func (s *Server) SetRoutines(r *routines.Store) { s.routines = r }

type runJSON struct {
	routines.Run
	// State is waiting or running while the run's turn is, and empty after.
	State string `json:"state"`
}

type routineJSON struct {
	routines.Routine
	Runs []runJSON `json:"runs"`
}

func (s *Server) writeRoutines(w http.ResponseWriter) {
	out := []routineJSON{}
	if s.routines != nil {
		for _, r := range s.routines.List() {
			row := routineJSON{Routine: r, Runs: []runJSON{}}
			for _, run := range r.Runs {
				state := ""
				switch s.engine.LiveState(run.Session) {
				case agent.StateIdle:
				case agent.StateDeciding:
					state = "waiting"
				default:
					state = "running"
				}
				row.Runs = append(row.Runs, runJSON{Run: run, State: state})
			}
			out = append(out, row)
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{"routines": out})
}

func (s *Server) getRoutines(w http.ResponseWriter, r *http.Request) { s.writeRoutines(w) }

// saveRoutine creates a routine, or replaces the one the path names.
func (s *Server) saveRoutine(w http.ResponseWriter, r *http.Request) {
	var body routines.Routine
	if !readJSON(w, r, &body) {
		return
	}
	body.ID = r.PathValue("id")
	if !s.cfg.HasProject(body.Project) {
		writeError(w, http.StatusBadRequest, "Choose a project for the routine")
		return
	}
	saved, err := s.routines.Save(body)
	if err != nil {
		writeRoutineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"id": saved.ID})
}

func (s *Server) deleteRoutine(w http.ResponseWriter, r *http.Request) {
	if err := s.routines.Delete(r.PathValue("id")); err != nil {
		writeRoutineError(w, err)
		return
	}
	s.writeRoutines(w)
}

func (s *Server) runRoutine(w http.ResponseWriter, r *http.Request) {
	run, err := s.routines.RunNow(r.PathValue("id"), s.engine)
	if err != nil {
		writeRoutineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, run)
}

func writeRoutineError(w http.ResponseWriter, err error) {
	status := http.StatusBadRequest
	if errors.Is(err, routines.ErrNotFound) {
		status = http.StatusNotFound
	}
	writeError(w, status, err.Error())
}
