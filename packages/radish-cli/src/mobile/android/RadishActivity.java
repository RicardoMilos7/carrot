package org.radish.host;

import android.app.Activity;
import android.content.Context;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.Insets;
import android.graphics.Rect;
import android.os.Build;
import android.os.Bundle;
import android.util.Log;
import android.view.Choreographer;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowInsets;
import android.view.WindowInsetsAnimation;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityNodeProvider;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.TextView;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;
import java.nio.charset.StandardCharsets;
import java.util.List;

/** Android's sole Activity, SurfaceView and main-loop adapter for a Radish app. */
@SuppressWarnings("deprecation") // Android 10 needs the legacy Insets path; Android 10-12 need legacy Back.
public final class RadishActivity extends Activity {
    private static final String TAG = "RadishMobile";
    static final int MOVE = 1, DOWN = 2, UP = 3, SCROLL = 4;
    static final int KEY_DOWN = 5, KEY_UP = 6, TEXT = 7, PREEDIT = 8, BLUR = 9;
    static final int ENTER_POINTER = 10, LEAVE_POINTER = 11, DRAG = 12, DOUBLE_CLICK = 13;
    static final int CONTEXT_MENU = 14, ACCESS_FOCUS = 15, ACCESS_ACTIVATE = 16, ACCESS_NUMBER = 17;
    static final int ACCESS_TEXT = 19, BACK = 20, SELECT = 22, REPLACE = 23, ACCESS_SCROLL = 24;
    static final int CANCEL_POINTER = 25;
    static final int MAX_TEXT = 64 * 1024;

    static { System.loadLibrary("radish_host"); }

    private static native long nativeCreate(int renderer);
    private static native void nativeDestroy(long token);
    private static native boolean nativeAttach(long token, Surface surface);
    private static native void nativeDetach(long token);
    private static native int nativeResize(long token, int width, int height, double density,
            int top, int right, int bottom, int left, int keyboard);
    private static native void nativeForeground(long token, boolean active);
    private static native int nativeFrame(long token, double millis);
    private static native int nativeEvent(long token, int kind, double x, double y, int a, int b, byte[] text);
    private static native byte[] nativeAccessibility(long token);

    private RadishSurface content;
    private OnBackInvokedCallback backCallback;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        String renderer = "auto";
        try {
            ActivityInfo info = getPackageManager().getActivityInfo(getComponentName(), PackageManager.GET_META_DATA);
            if (info.metaData != null) renderer = info.metaData.getString("org.radish.host.renderer", "auto");
        } catch (PackageManager.NameNotFoundException impossible) {
            Log.e(TAG, "Activity metadata unavailable", impossible);
        }
        long handle = nativeCreate("gpu".equals(renderer) ? 1 : "software".equals(renderer) ? 2 : 0);
        if (handle == 0) {
            showError("Could not start the Radish app.");
            return;
        }

        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
        } else {
            getWindow().getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
        getWindow().setStatusBarColor(Color.TRANSPARENT);
        getWindow().setNavigationBarColor(Color.TRANSPARENT);

        content = new RadishSurface(this, handle);
        setContentView(content);
        if (Build.VERSION.SDK_INT >= 33) {
            backCallback = this::onBackRequested;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCallback);
        }
    }

    private void showError(String message) {
        Log.e(TAG, message);
        TextView error = new TextView(this);
        error.setText(message);
        error.setPadding(24, 24, 24, 24);
        setContentView(error);
    }

    @Override protected void onResume() {
        super.onResume();
        if (content != null) content.resume();
    }

    @Override protected void onPause() {
        if (content != null) content.pause();
        super.onPause();
    }

    @Override protected void onDestroy() {
        if (Build.VERSION.SDK_INT >= 33 && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
            backCallback = null;
        }
        if (content != null) content.close();
        super.onDestroy();
    }

    @Override public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        if (content != null) content.configurationChanged();
    }

    @Override public void onBackPressed() {
        if (content == null || content.event(BACK) <= 0) super.onBackPressed();
    }

    // Registered at default priority, so the system IME consumes its own Back
    // action first. Otherwise Radish gets a chance to close a modal/popover.
    private void onBackRequested() {
        if (content == null || content.event(BACK) <= 0) finishAfterTransition();
    }

    static final class RadishSurface extends SurfaceView implements SurfaceHolder.Callback,
            Choreographer.FrameCallback {
        private final RadishActivity activity;
        private final RadishAccessibility accessibility;
        private final Choreographer clock = Choreographer.getInstance();
        private final ViewConfiguration gestures;
        private final Rect visibleFrame = new Rect();
        private final int[] windowPosition = new int[2];
        private long token;
        private boolean foreground, attached, framePosted, dirtyMetrics = true, refresh = true;
        private long previousFrame;
        private int surfaceWidth, surfaceHeight;
        private int safeTop, safeRight, safeBottom, safeLeft, keyboard;
        private int lastWidth, lastHeight, lastTop, lastRight, lastBottom, lastLeft, lastKeyboard;
        private float density = 1, lastDensity;
        private int pointer = -1;
        private float pressX, pressY, lastX, lastY;
        private boolean touch, hasScrollTarget, pan, longPress;
        private long tapAt;
        private float tapX, tapY;
        private int dead;
        private int editingId;
        private boolean showKeyboardOnFrame;
        private RadishInputConnection connection;

        private final Runnable contextPress = () -> {
            if (pointer >= 0 && touch && !pan && foreground
                    && event(CONTEXT_MENU, pressX / density, pressY / density, 0, 0, null) > 0) {
                longPress = true;
                event(CANCEL_POINTER);
            }
        };

        RadishSurface(RadishActivity activity, long token) {
            super(activity);
            this.activity = activity;
            this.token = token;
            gestures = ViewConfiguration.get(activity);
            accessibility = new RadishAccessibility(this);
            setFocusable(true);
            setFocusableInTouchMode(true);
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_YES);
            getHolder().addCallback(this);
            setOnApplyWindowInsetsListener((view, insets) -> {
                updateInsets(insets);
                return insets;
            });
            if (Build.VERSION.SDK_INT >= 30) {
                setWindowInsetsAnimationCallback(new WindowInsetsAnimation.Callback(
                        WindowInsetsAnimation.Callback.DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
                    @Override public WindowInsets onProgress(WindowInsets insets,
                            List<WindowInsetsAnimation> runningAnimations) {
                        updateInsets(insets);
                        return insets;
                    }
                });
            }
            configurationChanged();
            requestFocus();
        }

        @Override public void surfaceCreated(SurfaceHolder holder) {
            if (token == 0) return;
            attached = nativeAttach(token, holder.getSurface());
            surfaceWidth = surfaceHeight = 0;
            dirtyMetrics = refresh = true;
            previousFrame = 0;
            if (!attached) fail("Could not attach the Android drawing surface.");
        }

        @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
            surfaceWidth = width;
            surfaceHeight = height;
            dirtyMetrics = true;
            schedule();
        }

        @Override public void surfaceDestroyed(SurfaceHolder holder) {
            cancelPointer();
            attached = false;
            previousFrame = 0;
            lastWidth = lastHeight = 0;
            stopFrames();
            if (token != 0) nativeDetach(token);
        }

        @Override protected void onSizeChanged(int width, int height, int oldWidth, int oldHeight) {
            super.onSizeChanged(width, height, oldWidth, oldHeight);
            dirtyMetrics = true;
            schedule();
        }

        void configurationChanged() {
            float ratio = getResources().getDisplayMetrics().density;
            density = Float.isFinite(ratio) && ratio > 0 ? ratio : 1;
            dirtyMetrics = true;
            requestApplyInsets();
            schedule();
        }

        private void updateInsets(WindowInsets insets) {
            if (Build.VERSION.SDK_INT >= 30) {
                Insets safe = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                safeTop = safe.top;
                safeRight = safe.right;
                safeBottom = safe.bottom;
                safeLeft = safe.left;
                keyboard = insets.getInsets(WindowInsets.Type.ime()).bottom;
            } else {
                // Older Android exposes cutout and stable bar insets, but
                // resizes the View for IME when it can. Account only for
                // overlap still within the actual surface below.
                safeTop = insets.getStableInsetTop();
                safeRight = insets.getStableInsetRight();
                safeBottom = insets.getStableInsetBottom();
                safeLeft = insets.getStableInsetLeft();
                if (insets.getDisplayCutout() != null) {
                    safeTop = Math.max(safeTop, insets.getDisplayCutout().getSafeInsetTop());
                    safeRight = Math.max(safeRight, insets.getDisplayCutout().getSafeInsetRight());
                    safeBottom = Math.max(safeBottom, insets.getDisplayCutout().getSafeInsetBottom());
                    safeLeft = Math.max(safeLeft, insets.getDisplayCutout().getSafeInsetLeft());
                }
            }
            dirtyMetrics = true;
            schedule();
        }

        void resume() {
            if (token == 0) return;
            foreground = true;
            previousFrame = 0;
            dirtyMetrics = refresh = true;
            nativeForeground(token, true);
            requestApplyInsets();
            schedule();
        }

        void pause() {
            if (!foreground) return;
            cancelPointer();
            endEditor();
            event(BLUR);
            foreground = false;
            previousFrame = 0;
            stopFrames();
            nativeForeground(token, false);
        }

        void close() {
            pause();
            getHolder().removeCallback(this);
            accessibility.clear();
            if (token != 0) {
                nativeDestroy(token);
                token = 0;
            }
        }

        private void fail(String message) {
            close();
            new android.os.Handler(activity.getMainLooper()).post(() -> {
                if (!activity.isFinishing() && !activity.isDestroyed()) activity.showError(message);
            });
        }

        private void schedule() {
            if (foreground && attached && surfaceWidth > 0 && surfaceHeight > 0 && !framePosted) {
                framePosted = true;
                clock.postFrameCallback(this);
            }
        }

        private void stopFrames() {
            if (framePosted) clock.removeFrameCallback(this);
            framePosted = false;
        }

        @Override public void doFrame(long nanos) {
            framePosted = false;
            if (!foreground || !attached || token == 0) return;
            if (Build.VERSION.SDK_INT < 30) {
                getWindowVisibleDisplayFrame(visibleFrame);
                getLocationOnScreen(windowPosition);
                int overlap = visibleFrame.isEmpty() ? 0
                        : Math.max(0, windowPosition[1] + surfaceHeight - visibleFrame.bottom);
                int remaining = overlap > safeBottom ? overlap : 0;
                if (keyboard != remaining) { keyboard = remaining; dirtyMetrics = true; }
            }
            if (dirtyMetrics && !resize()) {
                fail("Could not update Radish's Android display size.");
                return;
            }
            // Choreographer uses the monotonic frame timestamp. Reset after
            // pause/resize rather than replaying time spent off screen.
            double millis = previousFrame == 0 ? 0 : Math.max(0, nanos - previousFrame) / 1_000_000.0;
            previousFrame = nanos;
            int result = nativeFrame(token, millis);
            if (result == -3) {
                close();
                activity.finish();
                return;
            }
            if (result < 0) {
                fail("Radish could not present an Android frame. Try the software renderer.");
                return;
            }
            if (result > 0 || refresh || showKeyboardOnFrame) {
                refresh = false;
                accessibility.update(nativeAccessibility(token));
                synchronizeEditor();
            }
            schedule();
        }

        private boolean resize() {
            dirtyMetrics = false;
            // Keep at least one backing pixel usable when the IME is animating
            // in a very small window. left/right/top/bottom are in surface px.
            int top = Math.min(safeTop, surfaceHeight - 1);
            int right = Math.min(safeRight, surfaceWidth - 1);
            int bottom = Math.min(safeBottom, surfaceHeight - top - 1);
            int left = Math.min(safeLeft, surfaceWidth - right - 1);
            int ime = Math.min(keyboard, surfaceHeight - top - 1);
            if (lastWidth == surfaceWidth && lastHeight == surfaceHeight && lastDensity == density &&
                    lastTop == top && lastRight == right && lastBottom == bottom &&
                    lastLeft == left && lastKeyboard == ime) return true;
            if (nativeResize(token, surfaceWidth, surfaceHeight, density, top, right, bottom, left, ime) < 0) {
                return false;
            }
            lastWidth = surfaceWidth;
            lastHeight = surfaceHeight;
            lastDensity = density;
            lastTop = top;
            lastRight = right;
            lastBottom = bottom;
            lastLeft = left;
            lastKeyboard = ime;
            refresh = true;
            return true;
        }

        float density() { return density; }
        RadishAccessibility.Editor editor() { return accessibility.editor(); }
        boolean activeEditor(int id) { return foreground && token != 0 && id != 0 && id == editingId; }
        @Override public AccessibilityNodeProvider getAccessibilityNodeProvider() { return accessibility; }

        int event(int kind) { return event(kind, 0, 0, 0, 0, null); }

        int event(int kind, double x, double y, int a, int b, String text) {
            if (!foreground || token == 0) return 0;
            if (text != null && (text.length() > MAX_TEXT ||
                    RadishInputConnection.utf8Offset(text, text.length()) < 0)) return -1;
            byte[] bytes = text == null ? null : text.getBytes(StandardCharsets.UTF_8);
            if (bytes != null && bytes.length > MAX_TEXT) return -1;
            refresh = true;
            schedule();
            return nativeEvent(token, kind, x, y, a, b, bytes);
        }

        private boolean pointerEvent(int kind, MotionEvent e, int index) {
            return event(kind, e.getX(index) / density, e.getY(index) / density,
                    modifierBits(e.getMetaState()), 0, null) > 0;
        }

        private void cancelPointer() {
            removeCallbacks(contextPress);
            if (pointer != -1) event(CANCEL_POINTER);
            pointer = -1;
            pan = longPress = false;
        }

        private static int wheelDelta(float delta) {
            if (!Float.isFinite(delta)) return 0;
            return (int)Math.max(Integer.MIN_VALUE, Math.min(Integer.MAX_VALUE, Math.round(delta * 1000.0)));
        }

        @Override public boolean onTouchEvent(MotionEvent e) {
            if (e.getPointerCount() == 0) { cancelPointer(); return true; }
            int index = e.getActionIndex();
            int id = e.getPointerId(index);
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    if (e.getToolType(index) == MotionEvent.TOOL_TYPE_MOUSE &&
                            (e.getButtonState() & MotionEvent.BUTTON_SECONDARY) != 0) {
                        pointerEvent(CONTEXT_MENU, e, index);
                        return true;
                    }
                    cancelPointer();
                    requestFocus();
                    pointer = id;
                    pressX = lastX = e.getX(index);
                    pressY = lastY = e.getY(index);
                    touch = e.getToolType(index) != MotionEvent.TOOL_TYPE_MOUSE;
                    hasScrollTarget = touch && accessibility.canPan(pressX / density, pressY / density);
                    showKeyboardOnFrame |= accessibility.editorAt(pressX / density, pressY / density);
                    pointerEvent(DOWN, e, index);
                    if (touch) postDelayed(contextPress, ViewConfiguration.getLongPressTimeout());
                    return true;
                case MotionEvent.ACTION_POINTER_DOWN:
                    removeCallbacks(contextPress);
                    return true; // Radish currently has one primary pointer.
                case MotionEvent.ACTION_MOVE:
                    index = e.findPointerIndex(pointer);
                    if (index < 0 || longPress) return true;
                    float x = e.getX(index), y = e.getY(index);
                    float dx = x - pressX, dy = y - pressY;
                    if (Math.hypot(dx, dy) >= gestures.getScaledTouchSlop()) {
                        removeCallbacks(contextPress);
                        if (!pan && hasScrollTarget) {
                            pan = true;
                            event(CANCEL_POINTER);
                        }
                    }
                    if (pan) {
                        event(SCROLL, pressX / density, pressY / density,
                                wheelDelta((lastX - x) / density), wheelDelta((lastY - y) / density), null);
                    } else {
                        pointerEvent(DRAG, e, index);
                    }
                    lastX = x;
                    lastY = y;
                    return true;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_POINTER_UP:
                    if (id != pointer) return true;
                    removeCallbacks(contextPress);
                    if (!pan && !longPress) {
                        pointerEvent(UP, e, index);
                        if (touch && Math.hypot(e.getX(index) - pressX, e.getY(index) - pressY)
                                < gestures.getScaledTouchSlop()) {
                            performClick();
                            long now = e.getEventTime();
                            if (tapAt != 0 && now - tapAt <= ViewConfiguration.getDoubleTapTimeout() &&
                                    Math.hypot(pressX - tapX, pressY - tapY) <= gestures.getScaledDoubleTapSlop()) {
                                pointerEvent(DOUBLE_CLICK, e, index);
                                tapAt = 0;
                            } else {
                                tapAt = now;
                                tapX = pressX;
                                tapY = pressY;
                            }
                        } else tapAt = 0;
                    } else tapAt = 0;
                    pointer = -1;
                    pan = longPress = false;
                    return true;
                case MotionEvent.ACTION_CANCEL:
                    cancelPointer();
                    tapAt = 0;
                    return true;
                default:
                    return super.onTouchEvent(e);
            }
        }

        @Override public boolean performClick() {
            super.performClick();
            return true;
        }

        @Override public boolean dispatchHoverEvent(MotionEvent e) {
            if (accessibility.hover(e)) return true;
            return super.dispatchHoverEvent(e);
        }

        @Override public boolean onHoverEvent(MotionEvent e) {
            int kind = e.getActionMasked() == MotionEvent.ACTION_HOVER_ENTER ? ENTER_POINTER
                    : e.getActionMasked() == MotionEvent.ACTION_HOVER_EXIT ? LEAVE_POINTER : MOVE;
            pointerEvent(kind, e, 0);
            return true;
        }

        @Override public boolean onGenericMotionEvent(MotionEvent e) {
            if (e.getActionMasked() == MotionEvent.ACTION_SCROLL) {
                int dx = wheelDelta(-e.getAxisValue(MotionEvent.AXIS_HSCROLL)
                        * gestures.getScaledHorizontalScrollFactor() / density);
                int dy = wheelDelta(-e.getAxisValue(MotionEvent.AXIS_VSCROLL)
                        * gestures.getScaledVerticalScrollFactor() / density);
                return event(SCROLL, e.getX() / density, e.getY() / density, dx, dy, null) > 0;
            }
            return super.onGenericMotionEvent(e);
        }

        private static int modifierBits(int meta) {
            meta = KeyEvent.normalizeMetaState(meta);
            return ((meta & KeyEvent.META_SHIFT_ON) != 0 ? 1 : 0)
                    | ((meta & KeyEvent.META_CTRL_ON) != 0 ? 2 : 0)
                    | ((meta & KeyEvent.META_ALT_ON) != 0 ? 4 : 0)
                    | ((meta & KeyEvent.META_META_ON) != 0 ? 8 : 0);
        }

        private static String keyName(int code) {
            switch (code) {
                case KeyEvent.KEYCODE_ENTER:
                case KeyEvent.KEYCODE_NUMPAD_ENTER: return "Enter";
                case KeyEvent.KEYCODE_DEL: return "Backspace";
                case KeyEvent.KEYCODE_FORWARD_DEL: return "Delete";
                case KeyEvent.KEYCODE_ESCAPE: return "Escape";
                case KeyEvent.KEYCODE_TAB: return "Tab";
                case KeyEvent.KEYCODE_DPAD_UP: return "ArrowUp";
                case KeyEvent.KEYCODE_DPAD_DOWN: return "ArrowDown";
                case KeyEvent.KEYCODE_DPAD_LEFT: return "ArrowLeft";
                case KeyEvent.KEYCODE_DPAD_RIGHT: return "ArrowRight";
                case KeyEvent.KEYCODE_DPAD_CENTER: return "Enter";
                case KeyEvent.KEYCODE_MOVE_HOME: return "Home";
                case KeyEvent.KEYCODE_MOVE_END: return "End";
                case KeyEvent.KEYCODE_PAGE_UP: return "PageUp";
                case KeyEvent.KEYCODE_PAGE_DOWN: return "PageDown";
                case KeyEvent.KEYCODE_SPACE: return " ";
                default: return code >= KeyEvent.KEYCODE_F1 && code <= KeyEvent.KEYCODE_F12
                        ? "F" + (code - KeyEvent.KEYCODE_F1 + 1) : null;
            }
        }

        boolean forwardKey(KeyEvent e) {
            if (e.getAction() == KeyEvent.ACTION_MULTIPLE) {
                return activeEditor(editingId) && event(TEXT, editingId, 0, 0, 0, e.getCharacters()) > 0;
            }
            int code = e.getKeyCode();
            if (code == KeyEvent.KEYCODE_BACK || code == KeyEvent.KEYCODE_VOLUME_UP ||
                    code == KeyEvent.KEYCODE_VOLUME_DOWN || code == KeyEvent.KEYCODE_VOLUME_MUTE) return false;
            boolean down = e.getAction() == KeyEvent.ACTION_DOWN;
            if (!down && e.getAction() != KeyEvent.ACTION_UP) return false;
            int mods = modifierBits(e.getMetaState());
            String key = keyName(code);
            int rune = e.getUnicodeChar();
            if ((rune & android.view.KeyCharacterMap.COMBINING_ACCENT) != 0) {
                if (down && editingId != 0) dead = rune & android.view.KeyCharacterMap.COMBINING_ACCENT_MASK;
                return editingId != 0;
            }
            if (rune < 32 || rune == 127 || !Character.isValidCodePoint(rune)) rune = 0;
            if (key == null && rune != 0) key = new String(Character.toChars(rune));
            if (key == null && code >= KeyEvent.KEYCODE_A && code <= KeyEvent.KEYCODE_Z) {
                key = Character.toString((char)('a' + code - KeyEvent.KEYCODE_A));
            }
            if (key == null) return false;
            int handled = event(down ? KEY_DOWN : KEY_UP, 0, 0, mods, e.getRepeatCount() > 0 ? 1 : 0, key);
            if (down && rune != 0 && (mods & (2 | 8)) == 0 && editingId != 0) {
                String value = new String(Character.toChars(rune));
                if (dead != 0) {
                    int joined = KeyEvent.getDeadChar(dead, rune);
                    value = joined == 0 ? new String(Character.toChars(dead)) + value
                            : new String(Character.toChars(joined));
                    dead = 0;
                }
                event(TEXT, editingId, 0, 0, 0, value);
                return true;
            }
            return handled > 0 || "Tab".equals(key);
        }

        @Override public boolean onKeyDown(int code, KeyEvent event) {
            return forwardKey(event) || super.onKeyDown(code, event);
        }

        @Override public boolean onKeyUp(int code, KeyEvent event) {
            return forwardKey(event) || super.onKeyUp(code, event);
        }

        @Override public boolean onKeyMultiple(int code, int repeats, KeyEvent event) {
            return forwardKey(event) || super.onKeyMultiple(code, repeats, event);
        }

        @Override public boolean onCheckIsTextEditor() { return activeEditor(editingId); }

        @Override public InputConnection onCreateInputConnection(EditorInfo info) {
            RadishAccessibility.Editor editor = editor();
            if (editor == null || !activeEditor(editor.id)) return null;
            if (connection != null) connection.discard();
            connection = new RadishInputConnection(this, editor, info);
            return connection;
        }

        private void endEditor() {
            if (connection != null) connection.discard();
            connection = null;
            editingId = 0;
            showKeyboardOnFrame = false;
            dead = 0;
            InputMethodManager keyboard = getContext().getSystemService(InputMethodManager.class);
            if (keyboard != null) keyboard.hideSoftInputFromWindow(getWindowToken(), 0);
        }

        private void synchronizeEditor() {
            RadishAccessibility.Editor current = editor();
            int id = current == null ? 0 : current.id;
            boolean manualShow = showKeyboardOnFrame;
            showKeyboardOnFrame = false;
            if (id == 0) {
                if (editingId != 0) endEditor();
                return;
            }
            InputMethodManager keyboard = getContext().getSystemService(InputMethodManager.class);
            boolean changed = id != editingId;
            if (changed) {
                if (connection != null) connection.discard();
                connection = null;
                editingId = id;
                if (keyboard != null) keyboard.restartInput(this);
            } else if (connection != null) {
                connection.update(current, keyboard);
            }
            if (changed || manualShow) {
                if (Build.VERSION.SDK_INT >= 30) {
                    WindowInsetsController controller = getWindowInsetsController();
                    if (controller != null) controller.show(WindowInsets.Type.ime());
                    else if (keyboard != null) keyboard.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT);
                } else if (keyboard != null) keyboard.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT);
            }
        }

        void requestKeyboardForEditor() {
            showKeyboardOnFrame = true;
            schedule();
        }
    }
}
