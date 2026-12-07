use std::io::ErrorKind;

use super::{
    ChannelEvent, ChannelTurnOutcome, ProcessExit, ShutdownReport, StopRequests, WriteOutcome,
    shutdown_report,
};

fn drained() -> ShutdownReport {
    ShutdownReport {
        leader_exit: Some(ProcessExit {
            success: true,
            code: Some(0),
        }),
        stdout_closed: true,
        stderr_closed: true,
        writer_closed: true,
        timed_out: false,
        batch_limit_reached: false,
        termination_error: None,
        wait_error: None,
        events: Vec::new(),
    }
}

#[test]
fn shutdown_errors_remain_visible_even_after_the_leader_and_streams_close() {
    for termination in [true, false] {
        let mut native = drained();
        if termination {
            native.termination_error = Some(ErrorKind::PermissionDenied);
        } else {
            native.wait_error = Some(ErrorKind::Other);
        }
        let channel = shutdown_report(native, vec![ChannelEvent::Diagnostic { code: "retained" }]);
        assert!(!channel.complete);
        assert_eq!(
            channel.termination_error,
            termination.then_some(ErrorKind::PermissionDenied)
        );
        assert_eq!(
            channel.wait_error,
            (!termination).then_some(ErrorKind::Other)
        );
        assert_eq!(channel.events.len(), 1);
        assert!(channel.leader_exit.is_some());
    }
}

#[test]
fn shutdown_requires_the_leader_and_all_three_drained_streams() {
    for missing in 0..4 {
        let mut native = drained();
        match missing {
            0 => native.leader_exit = None,
            1 => native.stdout_closed = false,
            2 => native.stderr_closed = false,
            _ => native.writer_closed = false,
        }
        native.timed_out = true;
        native.batch_limit_reached = true;
        let channel = shutdown_report(native, Vec::new());
        assert!(!channel.complete);
        assert!(channel.timed_out && channel.batch_limit_reached);
    }
    assert!(shutdown_report(drained(), Vec::new()).complete);
}

#[test]
fn a_later_unwritten_stop_cannot_erase_an_earlier_written_or_uncertain_stop() {
    for first in [
        WriteOutcome::Written { bytes: 8 },
        WriteOutcome::Indeterminate {
            bytes_confirmed: 0,
            kind: std::io::ErrorKind::BrokenPipe,
        },
    ] {
        for overlap in [false, true] {
            let mut stops = StopRequests::default();
            stops.requested(1, "stopped");
            if overlap {
                stops.requested(2, "stopped");
            }
            stops.write_completed(1, &first);
            if !overlap {
                stops.requested(2, "stopped");
            }
            stops.write_completed(2, &WriteOutcome::NotWritten);
            assert_eq!(
                stops.outcome("stopped", ChannelTurnOutcome::Failed),
                ChannelTurnOutcome::Interrupted,
                "the first stop still explains the native end: {first:?}, overlap={overlap}"
            );
            assert_eq!(
                stops.outcome("stopped", ChannelTurnOutcome::Failed),
                ChannelTurnOutcome::Failed
            );
            assert!(stops.turns.is_empty() && stops.writes.is_empty());
        }
    }
}

#[test]
fn late_positive_stop_receipts_cannot_rearm_retired_turns() {
    for outcome in [
        ChannelTurnOutcome::Completed,
        ChannelTurnOutcome::Interrupted,
    ] {
        for receipt in [
            WriteOutcome::Written { bytes: 8 },
            WriteOutcome::Indeterminate {
                bytes_confirmed: 0,
                kind: std::io::ErrorKind::BrokenPipe,
            },
        ] {
            let mut stops = StopRequests::default();
            stops.requested(1, "retired");
            assert_eq!(stops.outcome("retired", outcome), outcome);
            stops.write_completed(1, &receipt);
            assert!(stops.observed.is_empty());
            assert!(stops.turns.is_empty());
            assert!(stops.writes.is_empty());
        }
    }
}

#[test]
fn a_stop_request_turns_a_later_native_failure_into_an_interruption_only() {
    use ChannelTurnOutcome::{Completed, Failed, Interrupted};
    let mut stops = StopRequests::default();
    // Without a request every native outcome keeps its meaning.
    for outcome in [Completed, Failed, Interrupted] {
        assert_eq!(stops.outcome("plain", outcome), outcome);
    }
    // After a request an error, cancellation or abort is an interruption;
    // a native success that won the race stays a success.
    for (outcome, expected) in [
        (Failed, Interrupted),
        (Interrupted, Interrupted),
        (Completed, Completed),
    ] {
        stops.requested(1, "stopped");
        stops.write_completed(1, &WriteOutcome::Written { bytes: 8 });
        assert_eq!(stops.outcome("stopped", outcome), expected);
        // The request belongs to that turn only and is consumed by its end.
        assert_eq!(stops.outcome("stopped", Failed), Failed);
    }
    // An unknown write result may still have reached the native.
    stops.requested(2, "uncertain");
    stops.write_completed(
        2,
        &WriteOutcome::Indeterminate {
            bytes_confirmed: 0,
            kind: std::io::ErrorKind::BrokenPipe,
        },
    );
    assert_eq!(stops.outcome("uncertain", Failed), Interrupted);
    // A stop that positively never reached the pipe cannot explain the end,
    // unless another stop write of the same turn is still outstanding.
    stops.requested(3, "unwritten");
    stops.write_completed(3, &WriteOutcome::NotWritten);
    assert_eq!(stops.outcome("unwritten", Failed), Failed);
    stops.requested(4, "retried");
    stops.requested(5, "retried");
    stops.write_completed(4, &WriteOutcome::NotWritten);
    assert_eq!(stops.outcome("retried", Failed), Interrupted);
    assert!(stops.turns.is_empty());
    // Unrelated write receipts change nothing.
    stops.write_completed(99, &WriteOutcome::NotWritten);
    assert!(stops.writes.keys().all(|write| *write == 5));
}
