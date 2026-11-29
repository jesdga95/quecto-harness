package store

import (
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
)

// Routine identifies the scheduled turn and its permission ceiling.
type Routine struct {
	ID          string      `json:"id"`
	RunID       string      `json:"run_id"`
	Name        string      `json:"name"`
	Trigger     string      `json:"trigger"`
	ScheduledAt time.Time   `json:"scheduled_at"`
	Mode        config.Mode `json:"mode"`
	Status      string      `json:"status,omitempty"`
	Detail      string      `json:"detail,omitempty"`
	Finished    *time.Time  `json:"finished,omitempty"`
	Category    string      `json:"category,omitempty"`
}
