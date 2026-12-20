import java.io.IOException;
import java.lang.reflect.Array;
import java.math.BigDecimal;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;

final class CarrotMavenAdapter {
    static final int LIMIT = 1024 * 1024;

    private static Object dispatch(String operation, Map<?, ?> args) throws Throwable {
        return switch (operation) {
/*CARROT_DISPATCH*/
            default -> throw new IllegalArgumentException("unknown operation");
        };
    }

    private static boolean truth(Object value) {
        if (value instanceof Boolean result) return result;
        throw new IllegalArgumentException("expected boolean");
    }

    private static long integral(Object value, long min, long max) {
        if (!(value instanceof Long result) || result < min || result > max)
            throw new IllegalArgumentException("integer outside declared type");
        return result;
    }

    private static double decimal(Object value) {
        if (value instanceof Number n && Double.isFinite(n.doubleValue())) return n.doubleValue();
        throw new IllegalArgumentException("expected finite number");
    }

    private static float single(Object value) {
        float result = (float) decimal(value);
        if (!Float.isFinite(result)) throw new IllegalArgumentException("float outside declared type");
        return result;
    }

    private static String string(Object value) {
        if (value instanceof String result) return result;
        throw new IllegalArgumentException("expected string");
    }

    private static List<?> list(Object value) {
        if (value instanceof List<?> result) return result;
        throw new IllegalArgumentException("expected list");
    }

    private static Map<?, ?> record(Object value, int fields) {
        if (value instanceof Map<?, ?> result && result.size() == fields) return result;
        throw new IllegalArgumentException("expected record argument");
    }

    private static <T> List<T> typedList(Object value, Function<Object, T> convert) {
        List<?> source = list(value);
        List<T> result = new ArrayList<>(source.size());
        for (Object element : source) result.add(convert.apply(element));
        return result;
    }

    private static <T> Map<String, T> typedMap(Object value, Function<Object, T> convert) {
        if (!(value instanceof Map<?, ?> source)) throw new IllegalArgumentException("expected string-keyed map");
        Map<String, T> result = new LinkedHashMap<>();
        for (var entry : source.entrySet()) result.put(string(entry.getKey()), convert.apply(entry.getValue()));
        return result;
    }

    private static void write(Object value, StringBuilder out) throws ReflectiveOperationException {
        write(value, out, 0);
    }

    private static void write(Object value, StringBuilder out, int depth) throws ReflectiveOperationException {
        if (out.length() > LIMIT) throw new IllegalArgumentException("response exceeds 1 MiB");
        if (depth > 64) throw new IllegalArgumentException("response exceeds maximum nesting");
        if (value == null || value instanceof Boolean || value instanceof Byte || value instanceof Short
                || value instanceof Integer || value instanceof Long) {
            out.append(value);
        } else if (value instanceof Number n) {
            if (!Double.isFinite(n.doubleValue())) throw new IllegalArgumentException("non-finite result");
            out.append(n);
        } else if (value instanceof String text) {
            out.append('"');
            for (int i = 0; i < text.length(); i++) {
                char c = text.charAt(i);
                if (c == '"' || c == 92) out.append((char) 92).append(c);
                else if (c < 32 || Character.isSurrogate(c)) {
                    String hex = Integer.toHexString(c);
                    out.append((char) 92).append('u').append("0".repeat(4 - hex.length())).append(hex);
                } else out.append(c);
                if (out.length() > LIMIT) throw new IllegalArgumentException("response exceeds 1 MiB");
            }
            out.append('"');
        } else if (value instanceof Enum<?> entry) {
            write(entry.name(), out, depth + 1);
        } else if (value instanceof Record record) {
            out.append('{');
            boolean first = true;
            for (var field : record.getClass().getRecordComponents()) {
                if (!first) out.append(',');
                write(field.getName(), out, depth + 1);
                out.append(':');
                write(field.getAccessor().invoke(record), out, depth + 1);
                first = false;
            }
            out.append('}');
        } else if (value instanceof List<?> list) {
            out.append('[');
            boolean first = true;
            for (Object item : list) {
                if (!first) out.append(',');
                write(item, out, depth + 1);
                first = false;
            }
            out.append(']');
        } else if (value instanceof Map<?, ?> map) {
            out.append('{');
            boolean first = true;
            for (var entry : map.entrySet()) {
                if (!first) out.append(',');
                write(string(entry.getKey()), out, depth + 1);
                out.append(':');
                write(entry.getValue(), out, depth + 1);
                first = false;
            }
            out.append('}');
        } else if (value.getClass().isArray()) {
            out.append('[');
            int length = Array.getLength(value);
            for (int i = 0; i < length; i++) {
                if (i > 0) out.append(',');
                write(value instanceof byte[] bytes ? Byte.toUnsignedInt(bytes[i]) : Array.get(value, i), out, depth + 1);
            }
            out.append(']');
        } else throw new IllegalArgumentException("unsupported return shape");
    }

    public static void main(String[] args) throws Throwable {
        if (args.length != 3 || !args[0].matches("op_[0-9]+"))
            throw new IllegalArgumentException("expected operation, input, and output");
        byte[] raw;
        try (var input = Files.newInputStream(Path.of(args[1]))) {
            raw = input.readNBytes(LIMIT + 1);
        }
        if (raw.length > LIMIT) throw new IOException("request exceeds 1 MiB");
        String text = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(raw)).toString();
        Parser parser = new Parser(text);
        Object value = parser.value(0);
        parser.space();
        if (parser.at != text.length() || !(value instanceof Map<?, ?> arguments))
            throw new IllegalArgumentException("expected one argument object");
        StringBuilder json = new StringBuilder();
        Object response = null;
        Exception failure = null;
        try {
            response = dispatch(args[0], arguments);
        } catch (Exception exception) {
            failure = exception;
        }
        if (failure == null) {
            json.append("{\"success\":{\"value\":");
            write(response, json);
            json.append("},\"failure\":null}");
        } else {
            json.append("{\"success\":null,\"failure\":{\"type_name\":");
            write(failure.getClass().getName(), json);
            json.append(",\"description\":");
            String message = failure.getMessage();
            if (message == null) message = "";
            if (message.length() > 512) {
                int end = Character.isHighSurrogate(message.charAt(511)) ? 511 : 512;
                message = message.substring(0, end);
            }
            write(message, json);
            json.append("}}");
        }
        byte[] bytes = json.toString().getBytes(StandardCharsets.UTF_8);
        if (bytes.length > LIMIT) throw new IOException("response exceeds 1 MiB");
        Files.write(Path.of(args[2]), bytes, StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE);
    }

    private static final class Parser {
        final String text;
        int at;
        Parser(String text) { this.text = text; }

        IllegalArgumentException invalid() { return new IllegalArgumentException("invalid JSON at " + at); }

        void space() {
            while (at < text.length()) {
                char c = text.charAt(at);
                if (c != ' ' && c != 10 && c != 13 && c != 9) break;
                at++;
            }
        }

        boolean eat(char c) {
            space();
            if (at >= text.length() || text.charAt(at) != c) return false;
            at++;
            return true;
        }

        void expect(char c) {
            if (!eat(c)) throw invalid();
        }

        Object value(int depth) {
            space();
            if (at >= text.length() || depth > 64) throw invalid();
            return switch (text.charAt(at)) {
                case '"' -> quoted();
                case '{' -> object(depth + 1);
                case '[' -> array(depth + 1);
                case 't' -> { literal("true"); yield true; }
                case 'f' -> { literal("false"); yield false; }
                case 'n' -> { literal("null"); yield null; }
                default -> number();
            };
        }

        void literal(String token) {
            if (!text.startsWith(token, at)) throw invalid();
            at += token.length();
        }

        String quoted() {
            expect('"');
            StringBuilder result = new StringBuilder();
            while (at < text.length()) {
                char ch = text.charAt(at++);
                if (ch == '"') {
                    for (int i = 0; i < result.length(); i++) {
                        char c = result.charAt(i);
                        if (!Character.isSurrogate(c)) continue;
                        if (!Character.isHighSurrogate(c) || ++i == result.length()
                                || !Character.isLowSurrogate(result.charAt(i))) throw invalid();
                    }
                    return result.toString();
                }
                if (ch < 32) throw invalid();
                if (ch == 92) {
                    if (at == text.length()) throw invalid();
                    ch = switch (text.charAt(at++)) {
                        case '"', '/', 92 -> text.charAt(at - 1);
                        case 'b' -> 8;
                        case 'f' -> 12;
                        case 'n' -> 10;
                        case 'r' -> 13;
                        case 't' -> 9;
                        case 'u' -> unicode();
                        default -> throw invalid();
                    };
                }
                result.append(ch);
            }
            throw invalid();
        }

        char unicode() {
            if (at + 4 > text.length()) throw invalid();
            int value = 0;
            for (int end = at + 4; at < end; at++) {
                char c = text.charAt(at);
                int digit = c >= '0' && c <= '9' ? c - '0'
                    : c >= 'a' && c <= 'f' ? c - 'a' + 10
                    : c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1;
                if (digit < 0) throw invalid();
                value = value * 16 + digit;
            }
            return (char) value;
        }

        Map<String, Object> object(int depth) {
            expect('{');
            Map<String, Object> result = new LinkedHashMap<>();
            if (eat('}')) return result;
            do {
                String key = quoted();
                if (result.containsKey(key)) throw invalid();
                expect(':');
                result.put(key, value(depth));
            } while (eat(','));
            expect('}');
            return result;
        }

        List<Object> array(int depth) {
            expect('[');
            List<Object> result = new ArrayList<>();
            if (eat(']')) return result;
            do { result.add(value(depth)); } while (eat(','));
            expect(']');
            return result;
        }

        boolean digit() {
            return at < text.length() && text.charAt(at) >= '0' && text.charAt(at) <= '9';
        }

        void digits() {
            if (!digit()) throw invalid();
            while (digit()) at++;
        }

        Number number() {
            int start = at;
            if (at < text.length() && text.charAt(at) == '-') at++;
            if (!digit()) throw invalid();
            if (text.charAt(at) == '0') at++;
            else digits();
            boolean floatToken = false;
            if (at < text.length() && text.charAt(at) == '.') {
                at++;
                floatToken = true;
                digits();
            }
            if (at < text.length() && (text.charAt(at) == 'e' || text.charAt(at) == 'E')) {
                at++;
                floatToken = true;
                if (at < text.length() && (text.charAt(at) == '-' || text.charAt(at) == '+')) at++;
                digits();
            }
            if (at - start > 128) throw invalid();
            String number = text.substring(start, at);
            try {
                if (!floatToken) return Long.valueOf(number);
                return new BigDecimal(number);
            } catch (NumberFormatException e) {
                throw invalid();
            }
        }
    }
}
