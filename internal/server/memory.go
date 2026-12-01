package server

import (
	"errors"
	"net/http"

	"github.com/jesdga95/quecto-harness/internal/config"
)

// getMemory answers the notes. A file that cannot be read answers no notes
// and says why, so Settings can offer to replace it. One that is not a file
// is an error, since replacing it would lose what it holds.
func (s *Server) getMemory(w http.ResponseWriter, r *http.Request) {
	notes, err := s.cfg.Memory()
	if errors.Is(err, config.ErrMemoryNotFile) {
		writeError(w, http.StatusInternalServerError, err.Error())
		return
	}
	if err != nil {
		writeJSON(w, http.StatusOK, map[string]any{"notes": []string{}, "problem": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"notes": orEmpty(notes)})
}

// putMemory replaces the notes. base is what the caller edited from, and
// replace writes over a file that could not be read.
func (s *Server) putMemory(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Base    []string `json:"base"`
		Notes   []string `json:"notes"`
		Replace bool     `json:"replace"`
	}
	if !readJSON(w, r, &body) {
		return
	}
	var notes []string
	var err error
	if body.Replace {
		notes, err = s.cfg.ReplaceMemory(body.Notes)
	} else {
		notes, err = s.cfg.SetMemory(body.Base, body.Notes)
	}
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
