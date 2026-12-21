# Windows keep-awake acceptance check

Use Windows 11 with the native Radish runner. Expose a start/stop action for
each purpose. You can own one scope in each window and one in the application:

```carrot
use radish.{KeepAwakePurpose, KeepAwakeScope, WindowsKeepAwake}

let mut scope = KeepAwakeScope.new()
let mut host = WindowsKeepAwake.new("Playing the Radish presentation").unwrap()
scope.acquire(1, &mut host, KeepAwakePurpose.Display).unwrap()
// Keep scope alive until playback finishes; release(1) or drop scope then.
```

1. Before either action, open an elevated terminal and run `powercfg /requests`.
   Confirm this test app has not requested anything.
2. Start a display lease. Look for its reason under display and system. Start
   a second display lease in a second window; close the first, and confirm the
   second remains. Stop the second and confirm both entries disappear.
3. Start an application lease and look for the execution request. Traditional
   sleep systems may also show an implied system request. No display request
   should be active from this lease.
4. Close the app with active leases. Look for any leftover requests from it.
   Repeat with an explicit release followed by scope disposal.
5. On non-Windows, confirm matching calls return `Unsupported` and do not
   silently keep the host awake through another mechanism.

The Windows API respects system policy and is not a guarantee against manual
suspend or the lid closing. Do not change global sleep settings for this test.
