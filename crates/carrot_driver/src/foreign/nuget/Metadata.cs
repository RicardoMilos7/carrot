// No Assembly.Load or reflection over loaded user types here: only static ECMA-335 metadata and XML text.
using System;
using System.Collections.Generic;
using System.Collections.Immutable;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Xml;
using System.Xml.Linq;

internal static class Metadata
{
    internal sealed record Sig(string Kind, string Name, string Assembly, Sig[] Args, bool Nullable = false);
    internal sealed record Field(string Name, Sig Type);
    internal sealed record Shape(string Assembly, string FullName, string Name, string Kind, Field[] Fields, string[] Variants);
    internal sealed record Parameter(string Name, Sig Type);
    internal sealed record Operation(string Assembly, string Owner, string Name, string Kind, Parameter[] Parameters, Sig Return, string Summary, string? DocFile, int DocLine);
    internal sealed record Api(Shape[] Types, Operation[] Operations, string[] Skipped);
    private sealed record Definition(AssemblyData Data, TypeDefinitionHandle Handle, string Name, string Kind);
    private sealed class AssemblyData : IDisposable
    {
        internal readonly string Path, Name;
        internal readonly PEReader Pe;
        internal readonly MetadataReader Reader;
        internal readonly XDocument? Docs;
        internal readonly string? DocFile;
        internal AssemblyData(string path)
        {
            Path = path;
            Pe = new PEReader(File.OpenRead(path));
            if (!Pe.HasMetadata) throw new InvalidDataException($"{path} is not a managed ECMA-335 assembly");
            Reader = Pe.GetMetadataReader();
            if (!Reader.IsAssembly) throw new InvalidDataException("NuGet metadata must be an assembly");
            Name = Reader.GetString(Reader.GetAssemblyDefinition().Name);
            string xml = System.IO.Path.ChangeExtension(path, ".xml");
            if (File.Exists(xml) && new FileInfo(xml).Length <= 4 * 1024 * 1024)
            {
                using var input = File.OpenRead(xml);
                using var reader = XmlReader.Create(input, new XmlReaderSettings { DtdProcessing = DtdProcessing.Prohibit, XmlResolver = null, MaxCharactersInDocument = 4 * 1024 * 1024 });
                Docs = XDocument.Load(reader, LoadOptions.SetLineInfo); DocFile = xml;
            }
        }
        public void Dispose() => Pe.Dispose();
    }
    private static Sig Unsupported(string reason) => new("unsupported", reason, "", Array.Empty<Sig>());
    private static Sig Primitive(string name) => new("primitive", name, "", Array.Empty<Sig>());
    private static Sig Named(string name, string assembly) => name switch
    {
        "System.Void" or "System.Boolean" or "System.SByte" or "System.Byte" or "System.Int16" or "System.UInt16" or "System.Int32" or "System.UInt32" or "System.Int64" or "System.UInt64" or "System.Single" or "System.Double" or "System.String" => Primitive(name),
        _ => new("named", name, assembly, Array.Empty<Sig>())
    };
    private static string DefinitionName(MetadataReader reader, TypeDefinitionHandle handle)
    {
        var d = reader.GetTypeDefinition(handle); var name = reader.GetString(d.Name);
        if (!d.GetDeclaringType().IsNil) return "<nested>." + name;
        string space = reader.GetString(d.Namespace); return space.Length == 0 ? name : space + "." + name;
    }
    private static Sig Reference(MetadataReader reader, TypeReferenceHandle handle)
    {
        var r = reader.GetTypeReference(handle);
        string name = reader.GetString(r.Name), space = reader.GetString(r.Namespace);
        var scope = r.ResolutionScope;
        if (scope.Kind == HandleKind.TypeReference) return Unsupported("nested type");
        string assembly = scope.Kind == HandleKind.AssemblyReference ? reader.GetString(reader.GetAssemblyReference((AssemblyReferenceHandle)scope).Name) : reader.GetString(reader.GetAssemblyDefinition().Name);
        return Named(space.Length == 0 ? name : space + "." + name, assembly);
    }
    private static string TypeName(MetadataReader r, EntityHandle handle) => handle.IsNil ? "" : handle.Kind switch
    {
        HandleKind.TypeReference => Reference(r, (TypeReferenceHandle)handle).Name,
        HandleKind.TypeDefinition => DefinitionName(r, (TypeDefinitionHandle)handle),
        _ => ""
    };
    private sealed class Provider : ISignatureTypeProvider<Sig, object?>
    {
        public Sig GetPrimitiveType(PrimitiveTypeCode typeCode) => typeCode switch
        {
            PrimitiveTypeCode.Void => Primitive("System.Void"), PrimitiveTypeCode.Boolean => Primitive("System.Boolean"), PrimitiveTypeCode.SByte => Primitive("System.SByte"), PrimitiveTypeCode.Byte => Primitive("System.Byte"),
            PrimitiveTypeCode.Int16 => Primitive("System.Int16"), PrimitiveTypeCode.UInt16 => Primitive("System.UInt16"), PrimitiveTypeCode.Int32 => Primitive("System.Int32"), PrimitiveTypeCode.UInt32 => Primitive("System.UInt32"),
            PrimitiveTypeCode.Int64 => Primitive("System.Int64"), PrimitiveTypeCode.UInt64 => Primitive("System.UInt64"), PrimitiveTypeCode.Single => Primitive("System.Single"), PrimitiveTypeCode.Double => Primitive("System.Double"),
            PrimitiveTypeCode.String => Primitive("System.String"), _ => Unsupported(typeCode.ToString())
        };
        public Sig GetTypeFromDefinition(MetadataReader reader, TypeDefinitionHandle handle, byte rawTypeKind) => Named(DefinitionName(reader, handle), reader.GetString(reader.GetAssemblyDefinition().Name));
        public Sig GetTypeFromReference(MetadataReader reader, TypeReferenceHandle handle, byte rawTypeKind) => Reference(reader, handle);
        public Sig GetTypeFromSpecification(MetadataReader reader, object? genericContext, TypeSpecificationHandle handle, byte rawTypeKind) => reader.GetTypeSpecification(handle).DecodeSignature(this, genericContext);
        public Sig GetSZArrayType(Sig elementType) => new("array", "", "", new[] { elementType });
        public Sig GetArrayType(Sig elementType, ArrayShape shape) => Unsupported("non-vector array");
        public Sig GetGenericInstantiation(Sig genericType, ImmutableArray<Sig> typeArguments) => new("generic", genericType.Name, genericType.Assembly, typeArguments.ToArray());
        public Sig GetGenericMethodParameter(object? genericContext, int index) => Unsupported("generic method parameter");
        public Sig GetGenericTypeParameter(object? genericContext, int index) => Unsupported("generic type parameter");
        public Sig GetByReferenceType(Sig elementType) => Unsupported("ref/out parameter");
        public Sig GetPointerType(Sig elementType) => Unsupported("pointer");
        public Sig GetFunctionPointerType(MethodSignature<Sig> signature) => Unsupported("function pointer");
        public Sig GetPinnedType(Sig elementType) => Unsupported("pinned type");
        public Sig GetModifiedType(Sig modifier, Sig unmodifiedType, bool isRequired) => isRequired && modifier.Name != "System.Runtime.CompilerServices.IsExternalInit" ? Unsupported("required signature modifier") : unmodifiedType;
    }
    private static readonly Provider Types = new();
    private static bool Identifier(string name) => name.Length is > 0 and <= 100 && (char.IsAsciiLetter(name[0]) || name[0] == '_') && name.All(c => char.IsAsciiLetterOrDigit(c) || c == '_');
    private static bool Public(MethodDefinition m) => (m.Attributes & MethodAttributes.MemberAccessMask) == MethodAttributes.Public;
    private static string AttrName(MetadataReader r, CustomAttribute a)
    {
        var ctor = a.Constructor;
        return ctor.Kind switch
        {
            HandleKind.MemberReference => TypeName(r, r.GetMemberReference((MemberReferenceHandle)ctor).Parent),
            HandleKind.MethodDefinition => DefinitionName(r, r.GetMethodDefinition((MethodDefinitionHandle)ctor).GetDeclaringType()),
            _ => ""
        };
    }
    private static bool HasAttribute(MetadataReader reader, CustomAttributeHandleCollection attrs, string prefix) => attrs.Any(h => AttrName(reader, reader.GetCustomAttribute(h)).StartsWith(prefix, StringComparison.Ordinal));
    private static byte[] NullFlags(MetadataReader reader, CustomAttributeHandleCollection attrs, string name)
    {
        foreach (var handle in attrs)
        {
            var attr = reader.GetCustomAttribute(handle);
            if (AttrName(reader, attr) != "System.Runtime.CompilerServices." + name) continue;
            var blob = reader.GetBlobBytes(attr.Value);
            if (blob.Length == 5 && blob[0] == 1 && blob[1] == 0) return new[] { blob[2] };
            if (blob.Length >= 8 && blob[0] == 1 && blob[1] == 0)
            {
                int len = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(blob.AsSpan(2, 4));
                if (len >= 0 && len <= 1024 && blob.Length == len + 8) return blob.AsSpan(6, len).ToArray();
            }
        }
        return Array.Empty<byte>();
    }
    private static byte Context(MetadataReader reader, CustomAttributeHandleCollection attrs, byte fallback) => NullFlags(reader, attrs, "NullableContextAttribute").FirstOrDefault(fallback);
    private static Sig Nullable(Sig type, byte[] flags, byte context)
    {
        int i = 0;
        Sig Visit(Sig value)
        {
            byte flag = i < flags.Length ? flags[i++] : context;
            var args = value.Args.Select(Visit).ToArray();
            bool reference = value.Name == "System.String" || value.Kind is "named" or "array" or "generic";
            return value with { Args = args, Nullable = reference && flag == 2 };
        }
        return Visit(type);
    }
    private static string Classify(AssemblyData data, TypeDefinition d)
    {
        if ((d.Attributes & TypeAttributes.Interface) != 0) return "interface";
        string parent = TypeName(data.Reader, d.BaseType);
        if (parent == "System.Enum") return "enum";
        if (parent == "System.ValueType") return "record";
        if (parent == "System.MulticastDelegate" || parent == "System.Delegate") return "delegate";
        if ((d.Attributes & (TypeAttributes.Abstract | TypeAttributes.Sealed)) == (TypeAttributes.Abstract | TypeAttributes.Sealed)) return "static";
        if (d.GetMethods().Any(h => data.Reader.GetString(data.Reader.GetMethodDefinition(h).Name) == "<Clone>$")) return "record";
        return "handle";
    }
    private static string Key(Sig type) => type.Assembly + ":" + type.Name;
    internal static Api Scan(string[] rootReference, string[] reference, string[] classes)
    {
        var assemblies = new List<AssemblyData>();
        var skipped = new SortedSet<string>(StringComparer.Ordinal);
        try
        {
            // Only roots contribute public binding declarations. Referenced assemblies are resolved/staged separately;
            // unknown external nominal types are intentionally skipped rather than guessed as JSON records.
            foreach (var path in rootReference.OrderBy(p => p, StringComparer.Ordinal)) assemblies.Add(new AssemblyData(path));
            var definitions = new Dictionary<string, Definition>(StringComparer.Ordinal);
            foreach (var data in assemblies)
            {
                foreach (var h in data.Reader.TypeDefinitions)
                {
                    var d = data.Reader.GetTypeDefinition(h); var name = DefinitionName(data.Reader, h);
                    if ((d.Attributes & TypeAttributes.VisibilityMask) != TypeAttributes.Public) continue;
                    if (classes.Length != 0 && !classes.Contains(name, StringComparer.Ordinal)) continue;
                    if (d.GetGenericParameters().Count != 0 || !Identifier(data.Reader.GetString(d.Name))) { skipped.Add($"{name}: generic or nonportable type name"); continue; }
                    string kind = Classify(data, d);
                    if (kind == "delegate") { skipped.Add($"{name}: delegates are unsupported"); continue; }
                    if (definitions.Count >= 512) throw new InvalidDataException("NuGet public type count exceeds 512; select classes explicitly");
                    definitions.Add(data.Name + ":" + name, new Definition(data, h, name, kind));
                }
            }
            if (classes.Any(name => !definitions.Values.Any(d => d.Name == name))) throw new InvalidDataException("A selected NuGet class was not found or is unsupported");
            var invalid = definitions.Values.GroupBy(d => d.Name.Split('.').Last(), StringComparer.Ordinal).Where(g => g.Count() > 1).SelectMany(g => g).Select(d => d.Data.Name + ":" + d.Name).ToHashSet();
            bool ShapeSupported(Sig type, bool allowHandles, int depth = 0)
            {
                if (depth > 8) return false;
                switch (type.Kind)
                {
                    case "primitive": return true;
                    case "named":
                        if (!definitions.TryGetValue(Key(type), out var d) || invalid.Contains(Key(type)) || d.Kind == "static") return false;
                        return d.Kind is "record" or "enum" || allowHandles && !type.Nullable;
                    case "array": return type.Args.Length == 1 && type.Args[0].Name != "System.Void" && ShapeSupported(type.Args[0], false, depth + 1);
                    case "generic":
                        if (type.Name == "System.Nullable`1") return type.Args.Length == 1 && ShapeSupported(type.Args[0], false, depth + 1);
                        if (type.Name is "System.Collections.Generic.List`1" or "System.Collections.Generic.IList`1" or "System.Collections.Generic.IReadOnlyList`1") return type.Args.Length == 1 && ShapeSupported(type.Args[0], false, depth + 1);
                        if (type.Name is "System.Collections.Generic.Dictionary`2" or "System.Collections.Generic.IDictionary`2" or "System.Collections.Generic.IReadOnlyDictionary`2") return type.Args.Length == 2 && type.Args[0].Name == "System.String" && !type.Args[0].Nullable && ShapeSupported(type.Args[1], false, depth + 1);
                        return false;
                    default: return false;
                }
            }
            var shapes = new Dictionary<string, Shape>(StringComparer.Ordinal);
            foreach (var (key, def) in definitions.OrderBy(p => p.Key, StringComparer.Ordinal))
            {
                if (invalid.Contains(key)) { skipped.Add($"{def.Name}: ambiguous short type name"); continue; }
                var r = def.Data.Reader; var d = r.GetTypeDefinition(def.Handle); string simple = r.GetString(d.Name);
                var fields = new List<Field>(); var variants = new List<string>();
                bool bad = false;
                if (def.Kind == "enum")
                {
                    var seenValues = new HashSet<string>();
                    if (HasAttribute(r, d.GetCustomAttributes(), "System.FlagsAttribute")) bad = true;
                    foreach (var h in d.GetFields())
                    {
                        var f = r.GetFieldDefinition(h); if ((f.Attributes & (FieldAttributes.Public | FieldAttributes.Literal)) != (FieldAttributes.Public | FieldAttributes.Literal)) continue;
                        string name = r.GetString(f.Name); var constant = f.GetDefaultValue();
                        if (!Identifier(name) || constant.IsNil || !seenValues.Add(Convert.ToHexString(r.GetBlobBytes(r.GetConstant(constant).Value)))) { bad = true; break; }
                        variants.Add(name);
                    }
                    if (variants.Count == 0) bad = true;
                }
                else if (def.Kind == "record")
                {
                    if (HasAttribute(r, d.GetCustomAttributes(), "System.Text.Json.Serialization.")) bad = true;
                    byte ctx = Context(r, d.GetCustomAttributes(), 0);
                    foreach (var h in d.GetFields())
                    {
                        var f = r.GetFieldDefinition(h); if ((f.Attributes & FieldAttributes.FieldAccessMask) != FieldAttributes.Public || (f.Attributes & FieldAttributes.Static) != 0) continue;
                        var type = Nullable(f.DecodeSignature(Types, null), NullFlags(r, f.GetCustomAttributes(), "NullableAttribute"), ctx);
                        if (!Identifier(r.GetString(f.Name)) || (f.Attributes & FieldAttributes.InitOnly) != 0 || !ShapeSupported(type, false) || HasAttribute(r, f.GetCustomAttributes(), "System.Text.Json.Serialization.")) { bad = true; break; }
                        fields.Add(new Field(r.GetString(f.Name), type));
                    }
                    foreach (var h in d.GetProperties())
                    {
                        var p = r.GetPropertyDefinition(h); var accessors = p.GetAccessors();
                        if (accessors.Getter.IsNil || !Public(r.GetMethodDefinition(accessors.Getter)) || (r.GetMethodDefinition(accessors.Getter).Attributes & MethodAttributes.Static) != 0) continue;
                        var sig = p.DecodeSignature(Types, null); var type = Nullable(sig.ReturnType, NullFlags(r, p.GetCustomAttributes(), "NullableAttribute"), ctx);
                        string name = r.GetString(p.Name);
                        if (!Identifier(name) || accessors.Setter.IsNil || !Public(r.GetMethodDefinition(accessors.Setter)) || sig.ParameterTypes.Length != 0 || !ShapeSupported(type, false) || HasAttribute(r, p.GetCustomAttributes(), "System.Text.Json.Serialization.")) { bad = true; break; }
                        fields.Add(new Field(name, type));
                    }
                    if (fields.Count == 0 || fields.Count > 128 || fields.GroupBy(f => f.Name).Any(g => g.Count() != 1)) bad = true;
                }
                if (bad) { invalid.Add(key); skipped.Add($"{def.Name}: not a supported DTO/enum shape"); continue; }
                shapes.Add(key, new Shape(def.Data.Name, def.Name, simple, def.Kind, fields.ToArray(), variants.ToArray()));
            }
            // Reject recursive or dependent invalid DTOs; never emit infinitely recursive Carrot value types.
            bool ShapeAvailable(Sig type, HashSet<string> visiting)
            {
                if (type.Kind == "named" && definitions.TryGetValue(Key(type), out var d) && d.Kind == "record")
                {
                    if (!shapes.TryGetValue(Key(type), out var s) || !visiting.Add(Key(type))) return false;
                    bool ok = s.Fields.All(f => ShapeAvailable(f.Type, visiting)); visiting.Remove(Key(type)); return ok;
                }
                return (type.Kind != "named" || shapes.ContainsKey(Key(type))) && type.Args.All(a => ShapeAvailable(a, visiting));
            }
            foreach (var key in shapes.Keys.ToArray()) if (shapes[key].Kind == "record" && !shapes[key].Fields.All(f => ShapeAvailable(f.Type, new() { key })))
            { invalid.Add(key); skipped.Add($"{shapes[key].FullName}: recursive or unavailable DTO member"); shapes.Remove(key); }
            var operations = new List<Operation>();
            foreach (var (key, def) in definitions.OrderBy(p => p.Key, StringComparer.Ordinal))
            {
                if (!shapes.TryGetValue(key, out var owner)) continue;
                var r = def.Data.Reader; var d = r.GetTypeDefinition(def.Handle);
                byte typeContext = Context(r, d.GetCustomAttributes(), 0);
                foreach (var h in d.GetMethods())
                {
                    var m = r.GetMethodDefinition(h); if (!Public(m)) continue;
                    string name = r.GetString(m.Name); bool stat = (m.Attributes & MethodAttributes.Static) != 0; bool ctor = name == ".ctor";
                    if (name == ".cctor" || name.StartsWith('<')) continue;
                    string display = def.Name + "." + name;
                    if (name is "Dispose" or "DisposeAsync") continue; // Generated session owns deterministic disposal.
                    if (name.StartsWith("add_") || name.StartsWith("remove_") || name.StartsWith("op_") || m.GetGenericParameters().Count != 0 || (!ctor && !Identifier(name)) || (m.Attributes & MethodAttributes.PinvokeImpl) != 0)
                    { skipped.Add($"{display}: event/operator/generic/native or unsupported method"); continue; }
                    if (ctor && (owner.Kind != "handle" || (d.Attributes & TypeAttributes.Abstract) != 0) || !stat && !ctor && owner.Kind is "record" or "enum" or "static") continue;
                    var signature = m.DecodeSignature(Types, null);
                    if (signature.ParameterTypes.Length > 20 || signature.Header.CallingConvention == SignatureCallingConvention.VarArgs) { skipped.Add($"{display}: unsupported parameter count/calling convention"); continue; }
                    byte ctx = Context(r, m.GetCustomAttributes(), typeContext);
                    var parameters = new Dictionary<int, Parameter>();
                    Sig result = Nullable(signature.ReturnType, Array.Empty<byte>(), ctx);
                    foreach (var ph in m.GetParameters())
                    {
                        var p = r.GetParameter(ph); int seq = p.SequenceNumber;
                        if (seq == 0) { result = Nullable(signature.ReturnType, NullFlags(r, p.GetCustomAttributes(), "NullableAttribute"), ctx); continue; }
                        if (seq > signature.ParameterTypes.Length) continue;
                        var t = Nullable(signature.ParameterTypes[seq - 1], NullFlags(r, p.GetCustomAttributes(), "NullableAttribute"), ctx);
                        parameters.Add(seq, new Parameter(Identifier(r.GetString(p.Name)) ? r.GetString(p.Name) : $"arg{seq - 1}", t));
                    }
                    var args = Enumerable.Range(1, signature.ParameterTypes.Length).Select(i => parameters.GetValueOrDefault(i) ?? new Parameter($"arg{i-1}", Nullable(signature.ParameterTypes[i-1], Array.Empty<byte>(), ctx))).ToArray();
                    if (ctor) result = Named(def.Name, def.Data.Name);
                    if (!ShapeSupported(result, true) || args.Any(a => a.Type.Name == "System.Void" || !ShapeSupported(a.Type, true)) || !ShapeAvailable(result, new()) || args.Any(a => !ShapeAvailable(a.Type, new())))
                    { skipped.Add($"{display}: unsupported signature (generic/ref/out/delegate, external type, nullable handle, or async Task/ValueTask)"); continue; }
                    if (operations.Count >= 3000) throw new InvalidDataException("NuGet method count exceeds 3000; select classes explicitly");
                    var (summary, docFile, line) = Documentation(def.Data, def.Name, ctor ? "#ctor" : name, args);
                    operations.Add(new Operation(def.Data.Name, def.Name, name, ctor ? "constructor" : stat ? "static" : "instance", args, result, summary, docFile, line));
                }
            }
            var ordered = operations.OrderBy(o => o.Assembly, StringComparer.Ordinal).ThenBy(o => o.Owner, StringComparer.Ordinal).ThenBy(o => o.Name, StringComparer.Ordinal).ThenBy(o => string.Join(";", o.Parameters.Select(p => Format(p.Type))), StringComparer.Ordinal).ToArray();
            return new Api(shapes.Values.OrderBy(s => s.Name, StringComparer.Ordinal).ToArray(), ordered, skipped.ToArray());
        }
        finally { foreach (var data in assemblies) data.Dispose(); }
    }
    private static string Format(Sig type) => type.Kind == "array" ? Format(type.Args[0]) + "[]" : type.Args.Length == 0 ? type.Name : type.Name + "{" + string.Join(",", type.Args.Select(Format)) + "}";
    private static (string, string?, int) Documentation(AssemblyData data, string owner, string name, Parameter[] args)
    {
        if (data.Docs == null) return ("", null, 0);
        var key = "M:" + owner + "." + name + (args.Length == 0 ? "" : "(" + string.Join(",", args.Select(a => Format(a.Type))) + ")");
        var doc = data.Docs.Descendants("member").FirstOrDefault(x => (string?)x.Attribute("name") == key);
        if (doc == null) return ("", null, 0);
        var summary = string.Join(" ", (doc.Element("summary")?.Value ?? "").Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));
        var line = ((IXmlLineInfo)doc).LineNumber;
        return (summary.Length > 2048 ? summary[..2048] : summary, data.DocFile, line);
    }
}
