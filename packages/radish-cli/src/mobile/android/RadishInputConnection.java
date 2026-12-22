package org.radish.host;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.os.Build;
import android.text.InputType;
import android.text.TextUtils;
import android.view.KeyEvent;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.ExtractedText;
import android.view.inputmethod.ExtractedTextRequest;
import android.view.inputmethod.InputMethodManager;

/**
 * An Android IME connection to the focused Radish editor. Android reports
 * UTF-16 indices, while Carrot's owned strings and model edits use UTF-8 bytes.
 * Passwords never produce an editor snapshot or surrounding text here.
 */
final class RadishInputConnection extends BaseInputConnection {
    private static final int MAX_KEY_DELETE = 64;
    private final RadishActivity.RadishSurface view;
    private final int id;
    private final boolean secure;
    private boolean complete, closed;
    private String text;
    private int start, end;
    private int composingStart = -1, composingEnd = -1;
    private boolean existingComposition;
    private String draft = "";
    private int batch, extractToken;
    private boolean monitorExtractedText, selectionDirty;

    RadishInputConnection(RadishActivity.RadishSurface view, RadishAccessibility.Editor editor, EditorInfo info) {
        super(view, true);
        this.view = view;
        id = editor.id;
        secure = editor.secure;
        complete = editor.complete;
        text = editor.text;
        start = editor.start;
        end = editor.end;
        info.inputType = InputType.TYPE_CLASS_TEXT | (secure ? InputType.TYPE_TEXT_VARIATION_PASSWORD
                : editor.multiline ? InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
                : InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        info.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | (editor.multiline
                ? EditorInfo.IME_ACTION_NONE | EditorInfo.IME_FLAG_NO_ENTER_ACTION : EditorInfo.IME_ACTION_DONE);
        if (secure) info.imeOptions |= EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
        info.initialSelStart = start;
        info.initialSelEnd = end;
        if (Build.VERSION.SDK_INT >= 30 && complete) info.setInitialSurroundingText(text);
    }

    private boolean active() { return !closed && view.activeEditor(id); }

    /**
     * Invalidate without dispatching to a new widget: Android can deliver a
     * queued call to the old InputConnection after the focus already changed.
     */
    void discard() {
        closed = true;
        composingStart = composingEnd = -1;
        draft = text = "";
        batch = 0;
    }

    void update(RadishAccessibility.Editor editor, InputMethodManager keyboard) {
        if (!active() || editor.id != id || batch > 0) return;
        boolean changed = selectionDirty || complete != editor.complete || start != editor.start || end != editor.end
                || !text.equals(editor.text);
        // A controlled input may normalize edits from the IME in update().
        // Accept its authoritative selection after each successful frame.
        if (changed && composingStart >= 0 && !text.equals(editor.text)) clearComposition();
        complete = editor.complete;
        text = editor.text;
        start = editor.start;
        end = editor.end;
        selectionDirty = false;
        if (changed && keyboard != null && !secure) {
            keyboard.updateSelection(view, start, end, composingStart, candidateEnd());
            if (monitorExtractedText && complete) keyboard.updateExtractedText(view, extractToken, extracted());
        }
    }

    // Reject offsets that land between a surrogate pair or in the middle of
    // the corresponding UTF-8 scalar, including malformed Java input.
    static int utf8Offset(String s, int chars) {
        if (chars < 0 || chars > s.length()) return -1;
        int n = 0;
        for (int i = 0; i < chars; ++i) {
            char c = s.charAt(i);
            if (Character.isHighSurrogate(c)) {
                if (++i >= chars || !Character.isLowSurrogate(s.charAt(i))) return -1;
                n += 4;
            } else if (Character.isLowSurrogate(c)) {
                return -1;
            } else {
                n += c < 0x80 ? 1 : c < 0x800 ? 2 : 3;
            }
        }
        return n;
    }

    static int utf16Offset(String s, int bytes) {
        if (bytes < 0) return -1;
        int i = 0, n = 0;
        while (i < s.length() && n < bytes) {
            char c = s.charAt(i++);
            if (Character.isHighSurrogate(c)) {
                if (i == s.length() || !Character.isLowSurrogate(s.charAt(i++))) return -1;
                n += 4;
            } else if (Character.isLowSurrogate(c)) {
                return -1;
            } else {
                n += c < 0x80 ? 1 : c < 0x800 ? 2 : 3;
            }
        }
        return n == bytes ? i : -1;
    }

    static int floorBoundary(String s, int offset) {
        return offset > 0 && offset < s.length() && Character.isLowSurrogate(s.charAt(offset))
                && Character.isHighSurrogate(s.charAt(offset - 1)) ? offset - 1 : offset;
    }

    static int ceilBoundary(String s, int offset) {
        return floorBoundary(s, offset) == offset ? offset : offset + 1;
    }

    private static String validText(CharSequence value) {
        if (value == null) return "";
        if (value.length() > RadishActivity.MAX_TEXT) return null;
        String s = value.toString();
        int len = utf8Offset(s, s.length());
        return len >= 0 && len <= RadishActivity.MAX_TEXT ? s : null;
    }

    private int candidateEnd() {
        return composingStart < 0 ? -1 : composingStart + draft.length();
    }

    private String visibleText() {
        if (composingStart < 0 || composingEnd > text.length()) return text;
        return text.substring(0, composingStart) + draft + text.substring(composingEnd);
    }

    private int caretLeft() { return composingStart < 0 ? Math.min(start, end) : candidateEnd(); }
    private int caretRight() { return composingStart < 0 ? Math.max(start, end) : candidateEnd(); }

    @Override public CharSequence getTextBeforeCursor(int length, int flags) {
        if (!active() || !complete || length <= 0) return "";
        String visible = visibleText();
        int cursor = caretLeft();
        return visible.substring(ceilBoundary(visible, Math.max(0, cursor - length)), cursor);
    }

    @Override public CharSequence getTextAfterCursor(int length, int flags) {
        if (!active() || !complete || length <= 0) return "";
        String visible = visibleText();
        int cursor = caretRight();
        int limit = cursor + Math.min(length, visible.length() - cursor);
        return visible.substring(cursor, floorBoundary(visible, limit));
    }

    @Override public CharSequence getSelectedText(int flags) {
        if (!active() || !complete || composingStart >= 0 || start == end) return null;
        return text.substring(Math.min(start, end), Math.max(start, end));
    }

    @Override public int getCursorCapsMode(int modes) {
        return active() && complete ? TextUtils.getCapsMode(visibleText(), caretLeft(), modes) : 0;
    }

    private ExtractedText extracted() {
        ExtractedText result = new ExtractedText();
        result.text = visibleText();
        result.partialStartOffset = -1;
        result.partialEndOffset = -1;
        result.selectionStart = caretLeft();
        result.selectionEnd = caretRight();
        return result;
    }

    @Override public ExtractedText getExtractedText(ExtractedTextRequest request, int flags) {
        if (!active() || !complete) return null;
        if (request != null && (flags & GET_EXTRACTED_TEXT_MONITOR) != 0) {
            monitorExtractedText = true;
            extractToken = request.token;
        }
        return extracted();
    }

    @Override public boolean beginBatchEdit() {
        if (!active() || batch == Integer.MAX_VALUE) return false;
        batch++;
        return true;
    }

    @Override public boolean endBatchEdit() {
        if (batch == 0) return false;
        return --batch > 0;
    }

    private void clearComposition() {
        if (composingStart >= 0) view.event(RadishActivity.PREEDIT, id, 0, 0, 0, "");
        composingStart = composingEnd = -1;
        existingComposition = false;
        draft = "";
    }

    private boolean select(int a, int b) {
        if (!complete) return false;
        int l = utf8Offset(text, a), r = utf8Offset(text, b);
        if (l < 0 || r < 0) return false;
        if (a == start && b == end) return true;
        if (view.event(RadishActivity.SELECT, id, 0, l, r, null) <= 0) return false;
        start = a; end = b;
        selectionDirty = true;
        return true;
    }

    @Override public boolean setSelection(int start, int end) {
        if (!active() || !complete || utf8Offset(text, start) < 0 || utf8Offset(text, end) < 0) return false;
        clearComposition();
        return select(start, end);
    }

    @Override public boolean setComposingRegion(int start, int end) {
        if (!active() || !complete || utf8Offset(text, start) < 0 || utf8Offset(text, end) < 0) return false;
        clearComposition();
        composingStart = Math.min(start, end);
        composingEnd = Math.max(start, end);
        existingComposition = true;
        draft = text.substring(composingStart, composingEnd);
        return true;
    }

    @Override public boolean setComposingText(CharSequence input, int cursor) {
        if (!active()) return false;
        String value = validText(input);
        if (value == null) return false;
        if (composingStart < 0) {
            composingStart = Math.min(start, end);
            composingEnd = Math.max(start, end);
        }
        if (complete && !select(composingStart, composingEnd)) {
            clearComposition();
            return false;
        }
        existingComposition = false;
        draft = value;
        selectionDirty = true;
        return view.event(RadishActivity.PREEDIT, id, 0, 0, 0, draft) >= 0;
    }

    private boolean replace(int from, int to, String value, int cursor) {
        int l = utf8Offset(text, from), r = utf8Offset(text, to);
        if (l < 0 || r < l) return false;
        if (from == to && value.isEmpty()) return true;
        if (view.event(RadishActivity.REPLACE, id, 0, l, r, value) <= 0) return false;
        text = text.substring(0, from) + value + text.substring(to);
        start = end = from + value.length();
        selectionDirty = true;
        if (utf8Offset(text, text.length()) > RadishActivity.MAX_TEXT) {
            // The runtime deliberately does not publish offsets for oversized
            // fields. Use regular input until a complete snapshot is available.
            complete = false;
            text = "";
            start = end = 0;
            return true;
        }
        int destination = floorBoundary(text, Math.max(0, Math.min(text.length(), cursor)));
        return select(destination, destination);
    }

    @Override public boolean commitText(CharSequence input, int cursor) {
        if (!active()) return false;
        String value = validText(input);
        if (value == null) return false;
        int from = composingStart >= 0 ? composingStart : Math.min(start, end);
        int to = composingStart >= 0 ? composingEnd : Math.max(start, end);
        clearComposition();
        if (complete) {
            long where = cursor > 0 ? (long)from + value.length() + cursor - 1 : (long)from + cursor;
            return replace(from, to, value, (int)Math.max(0, Math.min(Integer.MAX_VALUE, where)));
        }
        return value.isEmpty() || view.event(RadishActivity.TEXT, id, 0, 0, 0, value) > 0;
    }

    @Override public boolean finishComposingText() {
        if (!active()) return false;
        if (composingStart < 0) return true;
        if (existingComposition) {
            clearComposition(); // The model already contains this marked range.
            return true;
        }
        return commitText(draft, 1);
    }

    private static int before(String s, int from, int count, boolean codePoints) {
        if (!codePoints) return floorBoundary(s, from - Math.min(from, count));
        for (int i = 0; i < count && from > 0; ++i) from = s.offsetByCodePoints(from, -1);
        return from;
    }

    private static int after(String s, int from, int count, boolean codePoints) {
        if (!codePoints) return ceilBoundary(s, from + Math.min(s.length() - from, count));
        for (int i = 0; i < count && from < s.length(); ++i) from = s.offsetByCodePoints(from, 1);
        return from;
    }

    private boolean delete(int before, int after, boolean codePoints) {
        if (!active() || before < 0 || after < 0 ||
                before > RadishActivity.MAX_TEXT || after > RadishActivity.MAX_TEXT) return false;
        if (before == 0 && after == 0) return true;
        if (composingStart >= 0 && !existingComposition && after == 0 && !draft.isEmpty()) {
            int from = before(draft, draft.length(), before, codePoints);
            return setComposingText(draft.substring(0, from), 1);
        }
        if (composingStart >= 0 && !finishComposingText()) return false;
        if (!complete) {
            // Never disclose or guess positions inside a secure/large field.
            // Basic Backspace/Delete are still available to the system IME.
            if (before > MAX_KEY_DELETE || after > MAX_KEY_DELETE) return false;
            for (int i = 0; i < before; ++i) view.event(RadishActivity.KEY_DOWN, 0, 0, 0, 0, "Backspace");
            for (int i = 0; i < after; ++i) view.event(RadishActivity.KEY_DOWN, 0, 0, 0, 0, "Delete");
            return true;
        }
        int low = Math.min(start, end), high = Math.max(start, end);
        int left = before(text, low, before, codePoints), right = after(text, high, after, codePoints);
        if (left == low && right == high) return true;
        int selected = high - low;
        boolean reversed = start > end;
        if (!replace(left, right, text.substring(low, high), left)) return false;
        return selected == 0 || select(reversed ? left + selected : left, reversed ? left : left + selected);
    }

    @Override public boolean deleteSurroundingText(int before, int after) {
        return delete(before, after, false);
    }

    @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
        return delete(before, after, true);
    }

    @Override public boolean sendKeyEvent(KeyEvent event) { return active() && view.forwardKey(event); }

    @Override public boolean performEditorAction(int action) {
        if (!active()) return false;
        if (!finishComposingText()) return false;
        boolean tab = action == EditorInfo.IME_ACTION_NEXT || action == EditorInfo.IME_ACTION_PREVIOUS;
        boolean sent = view.event(RadishActivity.KEY_DOWN, 0, 0,
                action == EditorInfo.IME_ACTION_PREVIOUS ? 1 : 0, 0, tab ? "Tab" : "Enter") > 0;
        if (action == EditorInfo.IME_ACTION_DONE) {
            InputMethodManager keyboard = view.getContext().getSystemService(InputMethodManager.class);
            if (keyboard != null) keyboard.hideSoftInputFromWindow(view.getWindowToken(), 0);
            return true;
        }
        return sent;
    }

    @Override public boolean performContextMenuAction(int action) {
        if (!active()) return false;
        if (action == android.R.id.selectAll) return complete && setSelection(0, text.length());
        ClipboardManager clipboard = view.getContext().getSystemService(ClipboardManager.class);
        if (clipboard == null) return false;
        if (action == android.R.id.paste || action == android.R.id.pasteAsPlainText) {
            ClipData clip = clipboard.getPrimaryClip();
            CharSequence item = clip == null || clip.getItemCount() == 0 ? null : clip.getItemAt(0).getText();
            return item != null && commitText(item, 1);
        }
        if (action == android.R.id.copy || action == android.R.id.cut) {
            CharSequence selection = getSelectedText(0);
            if (selection == null) return false;
            clipboard.setPrimaryClip(ClipData.newPlainText("Radish", selection));
            return action != android.R.id.cut || commitText("", 1);
        }
        return false;
    }

    @Override public void closeConnection() { discard(); }
}
