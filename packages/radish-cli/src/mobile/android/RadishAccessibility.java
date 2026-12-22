package org.radish.host;

import android.content.Context;
import android.graphics.Rect;
import android.os.Bundle;
import android.view.MotionEvent;
import android.view.View;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Projects framework semantics into Android virtual nodes, not a second view hierarchy. */
@SuppressWarnings("deprecation") // obtain(view, id) also supports Android 29-32.
final class RadishAccessibility extends AccessibilityNodeProvider {
    private static final int HOST = View.NO_ID;
    private static final int MAX_NODES = 8192;
    private final RadishActivity.RadishSurface view;
    private final AccessibilityManager manager;
    private Map<Integer, Node> nodes = new LinkedHashMap<>();
    private List<Node> paintOrder = Collections.emptyList();
    private List<Integer> roots = Collections.emptyList();
    private int inputFocus = HOST, accessFocus = HOST, hovered = HOST;
    private Editor editor;
    private byte[] published;

    RadishAccessibility(RadishActivity.RadishSurface view) {
        this.view = view;
        manager = view.getContext().getSystemService(AccessibilityManager.class);
    }

    static final class Editor {
        final int id, start, end; // Android offsets in UTF-16 code units.
        final boolean secure, multiline, complete;
        final String text;

        Editor(JSONObject json, Node node) {
            id = node.id;
            secure = node.secure || json.optBoolean("secure");
            multiline = json.optBoolean("multiline", node.multiline);
            String candidate = secure ? "" : json.optString("text", "");
            int s = RadishInputConnection.utf16Offset(candidate, json.optInt("start", -1));
            int e = RadishInputConnection.utf16Offset(candidate, json.optInt("end", -1));
            complete = !secure && json.optBoolean("textComplete", true) && s >= 0 && e >= 0;
            text = complete ? candidate : "";
            start = complete ? s : 0;
            end = complete ? e : 0;
        }
    }

    private static final class Node {
        final int id, parent;
        final String role, name, description, value;
        final boolean focused, enabled, checkable, checked, selected, multiline, secure;
        final boolean focusable, clickable, editable, adjustable, scrollable, pointerDrag, live;
        final float number, minimum, maximum, step;
        final double x, y, width, height;
        final List<Integer> children = new ArrayList<>();

        Node(JSONObject json, int parent) {
            id = json.optInt("id", -1);
            this.parent = parent;
            role = json.optString("role", "");
            name = json.optString("name", "");
            description = json.optString("description", "");
            secure = json.optBoolean("secure") || "password".equals(role);
            value = secure ? "" : json.optString("value", "");
            focused = json.optBoolean("focused");
            enabled = json.optBoolean("enabled", true);
            checkable = json.opt("checked") instanceof Boolean;
            checked = json.optBoolean("checked");
            selected = json.optBoolean("selected");
            live = json.optBoolean("live") && !secure;
            multiline = json.optBoolean("multiline");
            focusable = enabled && json.optBoolean("canFocus");
            clickable = enabled && json.optBoolean("canActivate");
            editable = enabled && json.optBoolean("canEdit");
            adjustable = enabled && json.optBoolean("canSetNumber");
            scrollable = enabled && json.optBoolean("scrollable");
            pointerDrag = enabled && json.optBoolean("pointerDrag");
            number = (float)json.optDouble("number");
            minimum = (float)json.optDouble("minimum");
            maximum = (float)json.optDouble("maximum");
            step = (float)json.optDouble("step", 1.0);
            x = json.optDouble("x", 0);
            y = json.optDouble("y", 0);
            width = Math.max(0, json.optDouble("width", 0));
            height = Math.max(0, json.optDouble("height", 0));
        }

        boolean contains(double a, double b) {
            return a >= x && a < x + width && b >= y && b < y + height;
        }

        boolean semantic() {
            return focusable || clickable || editable || scrollable || !name.isEmpty() || !value.isEmpty();
        }

        boolean hasRange() {
            return Float.isFinite(number) && Float.isFinite(minimum) && Float.isFinite(maximum)
                    && maximum > minimum;
        }
    }

    Editor editor() { return editor; }

    void update(byte[] bytes) {
        if (bytes == null || Arrays.equals(published, bytes)) return;
        try {
            JSONObject snapshot = new JSONObject(new String(bytes, StandardCharsets.UTF_8));
            JSONArray data = snapshot.getJSONArray("nodes");
            if (data.length() > MAX_NODES) return;
            Map<Integer, Node> next = new LinkedHashMap<>();
            List<Integer> newRoots = new ArrayList<>();
            int nextFocus = HOST;
            for (int i = 0; i < data.length(); ++i) {
                JSONObject raw = data.optJSONObject(i);
                if (raw == null) continue;
                int id = raw.optInt("id", -1);
                if (id <= 0 || next.containsKey(id)) continue;
                int parentId = raw.optInt("parent", 0);
                // Pre-order snapshots only accept a parent already installed.
                Node parent = next.get(parentId);
                Node node = new Node(raw, parent == null ? HOST : parent.id);
                if (parent == null) newRoots.add(id);
                else parent.children.add(id);
                next.put(id, node);
                if (node.focused && node.focusable) nextFocus = id;
            }
            JSONObject rawEditor = snapshot.optJSONObject("editor");
            Node editing = rawEditor == null ? null : next.get(rawEditor.optInt("id", -1));
            Editor nextEditor = editing != null && editing.focused && editing.editable
                    ? new Editor(rawEditor, editing) : null;

            if (!next.containsKey(accessFocus)) {
                if (accessFocus != HOST) sendEvent(accessFocus, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                accessFocus = HOST;
            }
            if (!next.containsKey(hovered)) {
                if (hovered != HOST) sendEvent(hovered, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT);
                hovered = HOST;
            }
            Editor previousEditor = editor;
            int previousFocus = inputFocus;
            nodes = next;
            paintOrder = new ArrayList<>(next.values());
            roots = newRoots;
            editor = nextEditor;
            inputFocus = nextFocus;
            published = bytes;
            if (accessEnabled() && view.getParent() != null) {
                AccessibilityEvent changed = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);
                changed.setSource(view);
                changed.setPackageName(view.getContext().getPackageName());
                changed.setContentChangeTypes(AccessibilityEvent.CONTENT_CHANGE_TYPE_SUBTREE);
                view.getParent().requestSendAccessibilityEvent(view, changed);
                if (previousFocus != inputFocus && inputFocus != HOST) {
                    sendEvent(inputFocus, AccessibilityEvent.TYPE_VIEW_FOCUSED);
                }
                reportTextChange(previousEditor, editor);
            }
        } catch (JSONException ignored) {
            // Keep the last complete projection. A partial or oversized
            // snapshot must not produce focus changes or stale actions.
        }
    }

    void clear() {
        nodes.clear();
        roots = Collections.emptyList();
        paintOrder = Collections.emptyList();
        inputFocus = accessFocus = hovered = HOST;
        editor = null;
        published = null;
    }

    boolean canPan(double x, double y) {
        for (int i = paintOrder.size() - 1; i >= 0; --i) {
            Node n = paintOrder.get(i);
            if (!n.contains(x, y)) continue;
            // Do not steal text selection or a widget-owned drag.
            if (n.editable || n.adjustable) return false;
            for (Node ancestor = n; ancestor != null; ancestor = nodes.get(ancestor.parent)) {
                if (ancestor.pointerDrag) return false;
                if (ancestor.scrollable) return true;
            }
            if (n.semantic()) return false;
        }
        return false;
    }

    boolean editorAt(double x, double y) {
        for (int i = paintOrder.size() - 1; i >= 0; --i) {
            Node n = paintOrder.get(i);
            if (n.contains(x, y) && (n.editable || n.clickable)) return n.editable;
        }
        return false;
    }

    private boolean accessEnabled() { return manager != null && manager.isEnabled(); }

    private void sendEvent(int id, int kind) {
        if (!accessEnabled() || view.getParent() == null) return;
        Node node = nodes.get(id);
        if (node == null) return;
        AccessibilityEvent event = AccessibilityEvent.obtain(kind);
        event.setSource(view, id);
        event.setPackageName(view.getContext().getPackageName());
        event.setClassName(className(node));
        event.setEnabled(node.enabled);
        event.setPassword(node.secure);
        if (!node.name.isEmpty()) event.setContentDescription(node.name);
        view.getParent().requestSendAccessibilityEvent(view, event);
    }

    private void reportTextChange(Editor before, Editor after) {
        if (before == null || after == null || before.id != after.id || !before.complete ||
                !after.complete || before.text.equals(after.text) || view.getParent() == null) return;
        int prefix = 0;
        int limit = Math.min(before.text.length(), after.text.length());
        while (prefix < limit && before.text.charAt(prefix) == after.text.charAt(prefix)) prefix++;
        prefix = RadishInputConnection.floorBoundary(before.text, prefix);
        int oldEnd = before.text.length(), newEnd = after.text.length();
        while (oldEnd > prefix && newEnd > prefix &&
                before.text.charAt(oldEnd - 1) == after.text.charAt(newEnd - 1)) {
            oldEnd--;
            newEnd--;
        }
        oldEnd = RadishInputConnection.ceilBoundary(before.text, oldEnd);
        newEnd = RadishInputConnection.ceilBoundary(after.text, newEnd);
        AccessibilityEvent event = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED);
        event.setSource(view, after.id);
        event.setPackageName(view.getContext().getPackageName());
        event.setClassName("android.widget.EditText");
        event.setEnabled(true);
        event.setBeforeText(before.text);
        event.getText().add(after.text);
        event.setFromIndex(prefix);
        event.setRemovedCount(oldEnd - prefix);
        event.setAddedCount(newEnd - prefix);
        view.getParent().requestSendAccessibilityEvent(view, event);
    }

    boolean hover(MotionEvent event) {
        if (!accessEnabled() || !manager.isTouchExplorationEnabled()) return false;
        int next = HOST;
        if (event.getActionMasked() != MotionEvent.ACTION_HOVER_EXIT) {
            double x = event.getX() / view.density(), y = event.getY() / view.density();
            for (int i = paintOrder.size() - 1; i >= 0; --i) {
                Node n = paintOrder.get(i);
                if (n.semantic() && n.contains(x, y)) { next = n.id; break; }
            }
        }
        if (next != hovered) {
            int old = hovered;
            hovered = next;
            if (next != HOST) sendEvent(next, AccessibilityEvent.TYPE_VIEW_HOVER_ENTER);
            if (old != HOST) sendEvent(old, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT);
        }
        return next != HOST || event.getActionMasked() == MotionEvent.ACTION_HOVER_EXIT;
    }

    private static String className(Node n) {
        if (n.editable || n.secure || "textbox".equals(n.role)) return "android.widget.EditText";
        switch (n.role) {
            case "button": return "android.widget.Button";
            case "checkbox":
            case "menuitemcheckbox": return "android.widget.CheckBox";
            case "switch": return "android.widget.Switch";
            case "radio":
            case "radiobutton":
            case "menuitemradio": return "android.widget.RadioButton";
            case "slider":
            case "spinbutton": return "android.widget.SeekBar";
            case "progress":
            case "progressbar": return "android.widget.ProgressBar";
            case "img":
            case "image": return "android.widget.ImageView";
            case "list":
            case "listbox": return "android.widget.ListView";
            default:
                return n.scrollable ? "android.widget.ScrollView" :
                        !n.name.isEmpty() ? "android.widget.TextView" : "android.view.ViewGroup";
        }
    }

    private Rect bounds(Node n) {
        float density = view.density();
        return new Rect((int)Math.floor(n.x * density), (int)Math.floor(n.y * density),
                (int)Math.ceil((n.x + n.width) * density), (int)Math.ceil((n.y + n.height) * density));
    }

    @Override public AccessibilityNodeInfo createAccessibilityNodeInfo(int id) {
        if (id == HOST) {
            AccessibilityNodeInfo root = AccessibilityNodeInfo.obtain(view);
            view.onInitializeAccessibilityNodeInfo(root);
            root.setClassName("android.view.ViewGroup");
            for (int child : roots) root.addChild(view, child);
            return root;
        }
        Node n = nodes.get(id);
        if (n == null) return null;
        AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(view, id);
        info.setPackageName(view.getContext().getPackageName());
        info.setClassName(className(n));
        if (n.parent == HOST) info.setParent(view);
        else info.setParent(view, n.parent);
        for (int child : n.children) info.addChild(view, child);

        Rect position = bounds(n);
        Rect localVisible = new Rect();
        boolean visible = view.isShown() && view.getLocalVisibleRect(localVisible)
                && Rect.intersects(localVisible, position);
        info.setVisibleToUser(visible);
        Rect relative = new Rect(position);
        Node parent = nodes.get(n.parent);
        if (parent != null) {
            Rect parentRect = bounds(parent);
            relative.offset(-parentRect.left, -parentRect.top);
        }
        info.setBoundsInParent(relative);
        int[] screen = new int[2];
        view.getLocationOnScreen(screen);
        position.offset(screen[0], screen[1]);
        info.setBoundsInScreen(position);
        info.setEnabled(n.enabled);
        info.setFocused(n.id == inputFocus);
        info.setAccessibilityFocused(n.id == accessFocus);
        info.setFocusable(n.focusable);
        info.setClickable(n.clickable || n.editable);
        info.setCheckable(n.checkable);
        info.setChecked(n.checked);
        info.setSelected(n.selected);
        info.setScrollable(n.scrollable);
        info.setHeading("heading".equals(n.role));
        info.setPassword(n.secure);
        info.setEditable(n.editable);
        info.setMultiLine(n.multiline);
        info.setLiveRegion(n.live ? View.ACCESSIBILITY_LIVE_REGION_POLITE : View.ACCESSIBILITY_LIVE_REGION_NONE);

        if (n.editable) {
            info.setHintText(n.name);
            if (!n.secure) {
                String value = editor != null && editor.id == id && editor.complete ? editor.text : n.value;
                // Match native EditText: an empty editor's accessible text is
                // its hint, explicitly marked as a hint rather than a value.
                // Some consumers (including UI Automator's XML) read only text.
                boolean showingHint = value.isEmpty() && !n.name.isEmpty();
                info.setText(showingHint ? n.name : value);
                info.setShowingHintText(showingHint);
                if (editor != null && editor.id == id && editor.complete) {
                    info.setTextSelection(editor.start, editor.end);
                    info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_SELECTION);
                }
            }
            if (!n.secure) info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_TEXT);
        } else {
            info.setText(n.name.isEmpty() ? n.value : n.name);
        }
        if (!n.description.isEmpty()) info.setContentDescription(n.description);
        if (n.hasRange()) {
            info.setRangeInfo(AccessibilityNodeInfo.RangeInfo.obtain(
                    AccessibilityNodeInfo.RangeInfo.RANGE_TYPE_FLOAT, n.minimum, n.maximum,
                    Math.max(n.minimum, Math.min(n.maximum, n.number))));
            if (n.adjustable) info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_PROGRESS);
        }
        if (n.semantic()) {
            info.addAction(id == accessFocus ? AccessibilityNodeInfo.AccessibilityAction.ACTION_CLEAR_ACCESSIBILITY_FOCUS
                    : AccessibilityNodeInfo.AccessibilityAction.ACTION_ACCESSIBILITY_FOCUS);
        }
        if (n.focusable && id != inputFocus) info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_FOCUS);
        if (n.clickable || n.editable) info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_CLICK);
        if (n.scrollable || n.adjustable) {
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_FORWARD);
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_BACKWARD);
        }
        if (n.scrollable) {
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_UP);
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_DOWN);
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_LEFT);
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_RIGHT);
        }
        return info;
    }

    @Override public AccessibilityNodeInfo findFocus(int kind) {
        int id = kind == AccessibilityNodeInfo.FOCUS_ACCESSIBILITY ? accessFocus : inputFocus;
        return id == HOST ? null : createAccessibilityNodeInfo(id);
    }

    @Override public List<AccessibilityNodeInfo> findAccessibilityNodeInfosByText(String query, int root) {
        if (query == null || query.isEmpty()) return Collections.emptyList();
        String needle = query.toLowerCase(Locale.ROOT);
        List<AccessibilityNodeInfo> matches = new ArrayList<>();
        for (Node n : paintOrder) {
            if (!(n.name.toLowerCase(Locale.ROOT).contains(needle)
                    || n.value.toLowerCase(Locale.ROOT).contains(needle))) continue;
            boolean within = root == HOST;
            for (Node ancestor = n; !within && ancestor != null; ancestor = nodes.get(ancestor.parent)) {
                within = ancestor.id == root;
            }
            if (within) matches.add(createAccessibilityNodeInfo(n.id));
            if (matches.size() == 50) break;
        }
        return matches;
    }

    @Override public boolean performAction(int id, int action, Bundle args) {
        if (id == HOST) return view.performAccessibilityAction(action, args);
        Node n = nodes.get(id);
        if (n == null) return false;
        if (action == AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS) {
            if (!accessEnabled() || id == accessFocus || !n.semantic()) return false;
            int old = accessFocus;
            accessFocus = id;
            if (old != HOST) sendEvent(old, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
            sendEvent(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
            return true;
        }
        if (action == AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS) {
            if (accessFocus != id) return false;
            accessFocus = HOST;
            sendEvent(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
            return true;
        }
        if (action == AccessibilityNodeInfo.ACTION_FOCUS && n.focusable) {
            view.requestFocus();
            return view.event(RadishActivity.ACCESS_FOCUS, 0, 0, id, 0, null) > 0;
        }
        if (action == AccessibilityNodeInfo.ACTION_CLICK) {
            if (n.clickable && view.event(RadishActivity.ACCESS_ACTIVATE, 0, 0, id, 0, null) > 0) {
                sendEvent(id, AccessibilityEvent.TYPE_VIEW_CLICKED);
                return true;
            }
            if (!n.editable) return false;
            view.requestFocus();
            view.requestKeyboardForEditor();
            return view.event(RadishActivity.ACCESS_FOCUS, 0, 0, id, 0, null) > 0;
        }
        if (action == AccessibilityNodeInfo.ACTION_SET_TEXT && n.editable && !n.secure && args != null) {
            CharSequence value = args.getCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE);
            return view.event(RadishActivity.ACCESS_TEXT, 0, 0, id, 0, value == null ? "" : value.toString()) > 0;
        }
        if (action == AccessibilityNodeInfo.ACTION_SET_SELECTION && editor != null && editor.id == id &&
                editor.complete && args != null) {
            int start = RadishInputConnection.utf8Offset(editor.text,
                    args.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, -1));
            int end = RadishInputConnection.utf8Offset(editor.text,
                    args.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, -1));
            return start >= 0 && end >= 0 && view.event(RadishActivity.SELECT, id, 0, start, end, null) > 0;
        }
        if (action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_PROGRESS.getId() &&
                n.adjustable && n.hasRange() && args != null) {
            float value = args.getFloat(AccessibilityNodeInfo.ACTION_ARGUMENT_PROGRESS_VALUE, Float.NaN);
            return Float.isFinite(value) && view.event(RadishActivity.ACCESS_NUMBER, value, 0, id, 0, null) > 0;
        }
        if (n.scrollable) {
            int direction = 0;
            if (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD ||
                    action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_DOWN.getId()) direction = 2;
            if (action == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD ||
                    action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_UP.getId()) direction = 1;
            if (action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_LEFT.getId()) direction = 3;
            if (action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_RIGHT.getId()) direction = 4;
            if (direction != 0 && view.event(RadishActivity.ACCESS_SCROLL, 0, 0, id, direction, null) > 0) {
                sendEvent(id, AccessibilityEvent.TYPE_VIEW_SCROLLED);
                return true;
            }
        }
        if (n.adjustable && n.hasRange() && (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD ||
                action == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD)) {
            float step = Float.isFinite(n.step) && n.step > 0 ? n.step : 1;
            float next = action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD ? n.number + step : n.number - step;
            return view.event(RadishActivity.ACCESS_NUMBER,
                    Math.max(n.minimum, Math.min(n.maximum, next)), 0, id, 0, null) > 0;
        }
        return false;
    }
}
