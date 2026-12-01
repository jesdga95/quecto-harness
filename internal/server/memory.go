package server

import (
	"errors"
	"net/http"

	"github.com/jesdga95/quecto-harness/internal/config"
)

func (s *Server) getMemory(w http.ResponseWriter, r *http.Request) {
	notes, err := s.cfg.Memory()
	if err != nil {
		writeError(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"notes": orEmpty(notes)})
}

// putMemory replaces the notes. base is what the caller edited from.
func (s *Server) putMemory(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Base  []string `json:"base"`
		Notes []string `json:"notes"`
	}
	if !readJSON(w, r, &body) {
		return
	}
	notes, err := s.cfg.SetMemory(body.Base, body.Notes)
	if err != nil {
		status := http.StatusBadRequest
		if errors.Is(err, config.ErrMemoryChanged) {
			status = http.StatusConflict
		}
		writeError(w, status, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"notes": orEmpty(notes)})
}
