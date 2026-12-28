# VK Fast background event processing

This is winit 0.30.13 from crates.io (upstream license texts included
unchanged). One Android change:

- While the activity is paused (`MainEvent::Pause` -> `running == false`) the
  Android event loop still dispatches queued user events and `AboutToWait`, and
  `ControlFlow::WaitUntil` deadlines still wake `ALooper_pollOnce`. The backend
  used to discard user-event wakes while paused (`PollEvent::Wake` returned
  early for `!self.running`) and forced a zero timeout only for redraws while
  running, so a `request_repaint` from a worker thread or an `on_end` callback
  was dropped until the activity resumed. VK Fast keeps playback, automatic
  track advancement and system media commands running with no window/surface,
  so user events now wake the loop and are dispatched while paused. Redraw
  requests are still ignored while suspended.
