import java.io.ByteArrayInputStream;
import java.io.DataInputStream;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.jar.JarFile;
import java.util.zip.ZipFile;
import kotlin.Metadata;
import kotlin.metadata.Attributes;
import kotlin.metadata.KmFunction;
import kotlin.metadata.KmProperty;
import kotlin.metadata.KmType;
import kotlin.metadata.KmValueParameter;
import kotlin.metadata.Visibility;
import kotlin.metadata.jvm.JvmExtensionsKt;
import kotlin.metadata.jvm.JvmMethodSignature;
import kotlin.metadata.jvm.KotlinClassMetadata;

// The application JAR is data. It is not on this process's classpath and we never load
// one of its classes. Only the installed, version-checked Kotlin metadata library decodes it.
@SuppressWarnings("deprecation")
class CarrotKotlinMetadata {
    static final int CLASS_LIMIT = 4 * 1024 * 1024;
    static final int OUTPUT_LIMIT = 4 * 1024 * 1024;

    private static void tooling(Path file, String title) throws IOException {
        try (JarFile jar = new JarFile(file.toFile(), false)) {
            var attrs = jar.getManifest().getMainAttributes();
            if (!title.equals(attrs.getValue("Implementation-Title"))
                    || !"JetBrains".equals(attrs.getValue("Implementation-Vendor"))
                    || !"2.2.21-release-469".equals(attrs.getValue("Implementation-Version"))
                    || attrs.getValue("Class-Path") != null) {
                throw new IOException("expected the matching Kotlin 2.2.21 compiler distribution: " + file);
            }
        }
    }

    private static byte[] read(JarFile jar, String name) throws IOException {
        var entry = jar.getJarEntry(name.replace('.', '/') + ".class");
        if (entry == null || entry.getSize() > CLASS_LIMIT)
            throw new IOException("missing or oversized Kotlin inspection input: " + name);
        try (var input = jar.getInputStream(entry)) {
            var data = input.readNBytes(CLASS_LIMIT + 1);
            if (data.length > CLASS_LIMIT) throw new IOException("oversized classfile: " + name);
            return data;
        }
    }

    private static String text(Object[] cp, int index) throws IOException {
        if (index > 0 && index < cp.length && cp[index] instanceof String value) return value;
        throw new IOException("invalid classfile UTF-8 constant");
    }

    private static Integer integer(Object[] cp, int index) throws IOException {
        if (index > 0 && index < cp.length && cp[index] instanceof Integer value) return value;
        throw new IOException("invalid classfile integer constant");
    }

    private static Object[] constants(DataInputStream data) throws IOException {
        Object[] cp = new Object[data.readUnsignedShort()];
        for (int i = 1; i < cp.length; i++) {
            switch (data.readUnsignedByte()) {
                case 1 -> cp[i] = data.readUTF();
                case 3 -> cp[i] = data.readInt();
                case 4, 9, 10, 11, 12, 17, 18 -> data.skipNBytes(4);
                case 5, 6 -> { data.skipNBytes(8); i++; }
                case 7, 8, 16, 19, 20 -> data.skipNBytes(2);
                case 15 -> data.skipNBytes(3);
                default -> throw new IOException("unsupported classfile constant");
            }
        }
        return cp;
    }

    private static void skipAttributes(DataInputStream data) throws IOException {
        for (int count = data.readUnsignedShort(); count > 0; count--) {
            data.skipNBytes(2);
            data.skipNBytes(Integer.toUnsignedLong(data.readInt()));
        }
    }

    private static Object element(DataInputStream data, Object[] cp, int depth) throws IOException {
        if (depth > 16) throw new IOException("classfile annotation exceeds nesting limit");
        return switch (data.readUnsignedByte()) {
            case 'B', 'C', 'I', 'S', 'Z' -> integer(cp, data.readUnsignedShort());
            case 's' -> text(cp, data.readUnsignedShort());
            case 'D', 'F', 'J', 'c' -> { data.skipNBytes(2); yield null; }
            case 'e' -> { data.skipNBytes(4); yield null; }
            case '@' -> {
                data.skipNBytes(2);
                annotation(data, cp, depth + 1);
                yield null;
            }
            case '[' -> {
                int size = data.readUnsignedShort();
                var result = new ArrayList<Object>(size);
                for (int i = 0; i < size; i++) result.add(element(data, cp, depth + 1));
                yield result;
            }
            default -> throw new IOException("invalid classfile annotation tag");
        };
    }

    private static Map<String, Object> annotation(DataInputStream data, Object[] cp, int depth) throws IOException {
        var fields = new LinkedHashMap<String,Object>();
        for (int count = data.readUnsignedShort(); count > 0; count--) {
            String name = text(cp, data.readUnsignedShort());
            if (fields.containsKey(name)) throw new IOException("duplicate classfile annotation member");
            fields.put(name, element(data, cp, depth + 1));
        }
        return fields;
    }

    private static Map<String,Object> metadata(byte[] bytes) throws IOException {
        var data = new DataInputStream(new ByteArrayInputStream(bytes));
        if (data.readInt() != 0xcafebabe) throw new IOException("not a classfile");
        data.skipNBytes(4);
        var cp = constants(data);
        data.skipNBytes(6);
        data.skipNBytes((long) data.readUnsignedShort() * 2);
        // fields and methods are irrelevant to the class annotation.
        for (int kind = 0; kind < 2; kind++) {
            for (int count = data.readUnsignedShort(); count > 0; count--) {
                data.skipNBytes(6);
                skipAttributes(data);
            }
        }
        Map<String,Object> result = null;
        for (int count = data.readUnsignedShort(); count > 0; count--) {
            String name = text(cp, data.readUnsignedShort());
            long size = Integer.toUnsignedLong(data.readInt());
            if (!name.equals("RuntimeVisibleAnnotations") && !name.equals("RuntimeInvisibleAnnotations")) {
                data.skipNBytes(size);
                continue;
            }
            if (size > CLASS_LIMIT) throw new IOException("oversized Kotlin classfile annotation area");
            byte[] raw = data.readNBytes((int) size);
            if (raw.length != size) throw new IOException("truncated classfile annotations");
            var annotations = new DataInputStream(new ByteArrayInputStream(raw));
            for (int n = annotations.readUnsignedShort(); n > 0; n--) {
                String type = text(cp, annotations.readUnsignedShort());
                var fields = annotation(annotations, cp, 0);
                if (type.equals("Lkotlin/Metadata;")) {
                    if (result != null) throw new IOException("duplicate Kotlin metadata annotation");
                    result = fields;
                }
            }
            if (annotations.available() != 0) throw new IOException("trailing classfile annotation data");
        }
        return result;
    }

    private static int[] integers(Map<String,Object> values, String name) {
        return ((List<?>) values.getOrDefault(name, List.of())).stream().mapToInt(Integer.class::cast).toArray();
    }

    private static String[] strings(Map<String,Object> values, String name) {
        return ((List<?>) values.getOrDefault(name, List.of())).stream().map(String.class::cast).toArray(String[]::new);
    }

    private static Metadata header(Map<String,Object> values) {
        return new Metadata() {
            @Override public int k() { return (int) values.getOrDefault("k", 1); }
            @Override public int[] mv() { return integers(values, "mv"); }
            @Override public int[] bv() { return integers(values, "bv"); }
            @Override public String[] d1() { return strings(values, "d1"); }
            @Override public String[] d2() { return strings(values, "d2"); }
            @Override public String xs() { return (String) values.getOrDefault("xs", ""); }
            @Override public String pn() { return (String) values.getOrDefault("pn", ""); }
            @Override public int xi() { return (int) values.getOrDefault("xi", 0); }
            @Override public Class<? extends java.lang.annotation.Annotation> annotationType() { return Metadata.class; }
        };
    }

    private static String mask(KmType type, int depth) throws IOException {
        if (type == null) return "?";
        if (depth > 12) throw new IOException("Kotlin metadata type exceeds nesting limit");
        StringBuilder text = new StringBuilder(Attributes.isNullable(type) ? "Y" : "N");
        if (!type.getArguments().isEmpty()) {
            text.append('(');
            for (var item : type.getArguments()) text.append(mask(item.getType(), depth + 1));
            text.append(')');
        }
        return text.toString();
    }

    private static boolean safe(String value) {
        return value != null && !value.isEmpty() && value.length() < 2048
            && value.chars().allMatch(c -> c >= 32 && c < 127);
    }

    private static void row(StringBuilder output, String owner, JvmMethodSignature signature, char kind,
                            String property, KmType result, List<KmValueParameter> parameters) throws IOException {
        if (signature == null || !safe(signature.getName()) || !safe(signature.getDescriptor())
                || parameters.size() > 24) return;
        output.append(owner).append('\t').append(signature.getName()).append('\t')
            .append(signature.getDescriptor()).append('\t').append(kind).append('\t')
            .append(mask(result, 0));
        if (kind == 'G') {
            output.append('\t').append(property.matches("[A-Za-z_][A-Za-z0-9_]{0,80}") ? property : "_");
        }
        for (KmValueParameter parameter : parameters) {
            String name = parameter.getName();
            if (!name.matches("[A-Za-z_][A-Za-z0-9_]{0,80}")) name = "_";
            output.append('\t').append(name).append('=').append(mask(parameter.getType(), 0));
        }
        output.append('\n');
        if (output.length() > OUTPUT_LIMIT) throw new IOException("Kotlin metadata output exceeds limit");
    }

    private static void functions(StringBuilder out, String owner, List<KmFunction> functions) throws IOException {
        for (var item : functions) {
            if (Attributes.getVisibility(item) == Visibility.PUBLIC
                    && item.getReceiverParameterType() == null && item.getContextReceiverTypes().isEmpty()
                    && item.getTypeParameters().isEmpty()) {
                row(out, owner, JvmExtensionsKt.getSignature(item), Attributes.isSuspend(item) ? 'S' : 'F',
                    null, item.getReturnType(), item.getValueParameters());
            }
        }
    }

    private static void properties(StringBuilder out, String owner, List<KmProperty> properties) throws IOException {
        for (var item : properties) {
            if (Attributes.getVisibility(item) == Visibility.PUBLIC && item.getReceiverParameterType() == null
                    && item.getContextReceiverTypes().isEmpty() && item.getTypeParameters().isEmpty()) {
                row(out, owner, JvmExtensionsKt.getGetterSignature(item), 'G', item.getName(), item.getReturnType(), List.of());
                if (item.getSetterParameter() != null)
                    row(out, owner, JvmExtensionsKt.getSetterSignature(item), 'F', null, null, List.of(item.getSetterParameter()));
            }
        }
    }

    public static void main(String[] args) throws IOException {
        if (args.length != 4) throw new IOException("expected metadata jar, runtime jar, input jar, and qualified classes");
        tooling(Path.of(args[0]), "kotlin-metadata-jvm");
        tooling(Path.of(args[1]), "kotlin-stdlib");
        var names = Files.readAllLines(Path.of(args[3]));
        if (names.size() > 192) throw new IOException("too many classes for Kotlin metadata inspection");
        StringBuilder result = new StringBuilder();
        try (var jar = new JarFile(Path.of(args[2]).toFile(), false, ZipFile.OPEN_READ, Runtime.Version.parse("21"))) {
            for (String owner : names) {
                if (!owner.matches("[A-Za-z_][A-Za-z0-9_.]{0,239}")) throw new IOException("invalid class name");
                var values = metadata(read(jar, owner));
                if (values == null) continue;
                var header = header(values);
                int[] version = header.mv();
                if (version.length < 2 || version[0] > 2 || (version[0] == 2 && version[1] > 2))
                    throw new IOException("Kotlin metadata newer than pinned compiler 2.2.21: " + owner);
                var decoded = KotlinClassMetadata.readStrict(header);
                if (decoded instanceof KotlinClassMetadata.Class c) {
                    var item = c.getKmClass();
                    functions(result, owner, item.getFunctions());
                    properties(result, owner, item.getProperties());
                    for (var constructor : item.getConstructors())
                        if (Attributes.getVisibility(constructor) == Visibility.PUBLIC)
                            row(result, owner, JvmExtensionsKt.getSignature(constructor),
                                Attributes.isData(item) && !Attributes.isSecondary(constructor) ? 'D' : 'F',
                                null, null, constructor.getValueParameters());
                } else if (decoded instanceof KotlinClassMetadata.FileFacade f) {
                    functions(result, owner, f.getKmPackage().getFunctions());
                    properties(result, owner, f.getKmPackage().getProperties());
                } else if (decoded instanceof KotlinClassMetadata.MultiFileClassPart p) {
                    functions(result, owner, p.getKmPackage().getFunctions());
                    properties(result, owner, p.getKmPackage().getProperties());
                }
            }
        }
        System.out.print(result);
    }
}
