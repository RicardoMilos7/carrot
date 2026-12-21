# Verify a Radish keep-awake provider

Radish does not inhibit sleep by default. A host that offers a native inhibitor
implements `KeepAwakeProvider`, returning a `KeepAwakeLease` containing the
provider's own release callback. Unsupported requests return
`KeepAwakeError.Unsupported`. A `KeepAwakeScope` owns the leases for one window or
app and releases them on explicit disposal or scope drop.

On each OS where an app supplies a provider:

1. Set a short idle timeout or use the OS's inhibitor inspector. Confirm launch,
   ordinary editing, and closing an untouched window do not register requests.
2. Trigger the app's display-mode request yourself. Confirm the display stays
   awake and that a separate window can acquire its own lease. Release the
   first window's lease; the second remains active.
3. Close the second window and check that all display inhibitors disappear
   without restarting the process. Repeat with application suspension only,
   verifying that it does not silently request display inhibition.
4. Trigger an unsupported or refused request and confirm the app surfaces the
   reason without creating a fallback lease.
5. Exit cleanly with both lease types active and confirm the OS reports neither
   afterward. Forced process termination is an OS cleanup check, not a
   guarantee that application callbacks execute.

The built-in test uses an in-process mock. Passing it does not establish
support or behavior on a particular operating system.
