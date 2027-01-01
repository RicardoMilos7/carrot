// Generated NuGet runtime host. This is the only lane that loads or invokes third-party CLR assemblies.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.Loader;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Threading;

internal static class Host
{
    const int Limit = 1024 * 1024, MaxHandles = 1024;
    sealed record Sig(string Kind, string Name, string Assembly, Sig[] Args, bool Nullable = false);
    sealed record Shape(string Assembly, string FullName, string Name, string Kind);
    sealed record Parameter(string Name, Sig Type);
    sealed record Operation(string Assembly, string Owner, string Name, string Kind, Parameter[] Parameters, Sig Return);
    sealed record Asset(string Path, string Sha256);
    sealed record Data(Asset[] Assemblies, Shape[] Types, Operation[] Operations);
    static readonly JsonSerializerOptions Json = new() { PropertyNamingPolicy = null, PropertyNameCaseInsensitive = true, IncludeFields = true, MaxDepth = 64, Converters = { new JsonStringEnumConverter(allowIntegerValues: false), new ByteArrayConverter() } };
    static readonly Dictionary<string, string> AssemblyPaths = new(StringComparer.OrdinalIgnoreCase);
    static readonly Dictionary<string, Assembly> Loaded = new(StringComparer.OrdinalIgnoreCase);
    static readonly Dictionary<long, object> Handles = new();
    static readonly Dictionary<string, Shape> Shapes = new(StringComparer.Ordinal);
    static long NextHandle;
    static Data? data;
    sealed class ByteArrayConverter : JsonConverter<byte[]>
    {
        public override byte[] Read(ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options)
        {
            if (reader.TokenType != JsonTokenType.StartArray) throw new JsonException("Expected byte array");
            var bytes = new List<byte>();
            while (reader.Read() && reader.TokenType != JsonTokenType.EndArray) { if (bytes.Count >= Limit) throw new JsonException("Byte array exceeds limit"); bytes.Add(reader.GetByte()); }
            if (reader.TokenType != JsonTokenType.EndArray) throw new JsonException("Unclosed byte array");
            return bytes.ToArray();
        }
        public override void Write(Utf8JsonWriter writer, byte[] value, JsonSerializerOptions options)
        {
            if (value.Length > Limit) throw new JsonException("Byte array exceeds limit");
            writer.WriteStartArray(); foreach (byte b in value) writer.WriteNumberValue(b); writer.WriteEndArray();
        }
    }
    sealed class BoundedStream : MemoryStream
    {
        public override void Write(byte[] buffer, int offset, int count) { if (Length + count > Limit) throw new IOException("NuGet reply exceeds 1 MiB"); base.Write(buffer, offset, count); }
        public override void Write(ReadOnlySpan<byte> buffer) { if (Length + buffer.Length > Limit) throw new IOException("NuGet reply exceeds 1 MiB"); base.Write(buffer); }
        public override void WriteByte(byte value) { if (Length >= Limit) throw new IOException("NuGet reply exceeds 1 MiB"); base.WriteByte(value); }
    }
    static void Init()
    {
        data = JsonSerializer.Deserialize<Data>(Convert.FromHexString(GeneratedData.Hex), Json) ?? throw new InvalidDataException("Invalid managed operation table");
        var digests = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var asset in data.Assemblies)
        {
            if (!Path.IsPathFullyQualified(asset.Path) || File.GetAttributes(asset.Path).HasFlag(FileAttributes.ReparsePoint)) throw new InvalidDataException("Invalid runtime assembly path");
            using var stream = File.OpenRead(asset.Path);
            if (stream.Length > 64 * 1024 * 1024 || !Convert.ToHexString(SHA256.HashData(stream)).Equals(asset.Sha256, StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("Managed runtime asset changed after preparation");
            var name = AssemblyName.GetAssemblyName(asset.Path).Name ?? throw new InvalidDataException("Invalid managed assembly name");
            if (AssemblyPaths.ContainsKey(name)) { if (!string.Equals(digests[name], asset.Sha256, StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException($"Conflicting runtime assembly {name}"); continue; }
            AssemblyPaths.Add(name, asset.Path); digests.Add(name, asset.Sha256);
        }
        foreach (var value in data.Types) Shapes.Add(value.Assembly + ":" + value.FullName, value);
        AssemblyLoadContext.Default.Resolving += (_, name) => name.Name != null && AssemblyPaths.ContainsKey(name.Name) ? Load(name.Name) : null;
    }
    static Assembly Load(string name)
    {
        if (Loaded.TryGetValue(name, out var assembly)) return assembly;
        if (!AssemblyPaths.TryGetValue(name, out var file)) throw new InvalidDataException($"Missing runtime assembly '{name}'");
        assembly = AssemblyLoadContext.Default.LoadFromAssemblyPath(file); Loaded.Add(name, assembly); return assembly;
    }
    static Type ResolveType(Sig type)
    {
        if (type.Kind == "primitive") return Type.GetType(type.Name, true)!;
        if (type.Kind == "named") return Load(type.Assembly).GetType(type.Name, true)!;
        if (type.Kind == "array") return ResolveType(type.Args.Single()).MakeArrayType();
        if (type.Kind == "generic")
        {
            Type definition = type.Name switch
            {
                "System.Nullable`1" => typeof(Nullable<>),
                "System.Collections.Generic.List`1" => typeof(List<>),
                "System.Collections.Generic.IList`1" => typeof(IList<>),
                "System.Collections.Generic.IReadOnlyList`1" => typeof(IReadOnlyList<>),
                "System.Collections.Generic.Dictionary`2" => typeof(Dictionary<,>),
                "System.Collections.Generic.IDictionary`2" => typeof(IDictionary<,>),
                "System.Collections.Generic.IReadOnlyDictionary`2" => typeof(IReadOnlyDictionary<,>),
                _ => throw new InvalidDataException("Unsupported managed generic type")
            };
            return definition.MakeGenericType(type.Args.Select(ResolveType).ToArray());
        }
        throw new InvalidDataException("Unsupported managed type");
    }
    static bool IsHandle(Sig type) => type.Kind == "named" && Shapes.TryGetValue(type.Assembly + ":" + type.Name, out var shape) && shape.Kind is "handle" or "interface";
    static object? Argument(Sig sig, JsonElement value)
    {
        var type = ResolveType(sig);
        if (IsHandle(sig)) return GetHandle(value.GetInt64(), type);
        if (value.ValueKind == JsonValueKind.Null && !sig.Nullable && sig.Name != "System.Nullable`1") throw new JsonException("Unexpected null managed argument");
        return value.Deserialize(type, Json);
    }
    static object GetHandle(long id, Type type)
    {
        if (!Handles.TryGetValue(id, out var value) || !type.IsInstanceOfType(value)) throw new ArgumentException("Stale or wrong-type managed handle");
        return value;
    }
    static long AddHandle(object value)
    {
        if (Handles.Count >= MaxHandles || NextHandle == long.MaxValue) throw new InvalidOperationException("Managed handle limit reached");
        // Two aliases for one native object can lead to double disposal. The second returned reference reuses its live identity.
        foreach (var entry in Handles) if (ReferenceEquals(entry.Value, value)) return entry.Key;
        long id = ++NextHandle; Handles.Add(id, value); return id;
    }
    static void DisposeObject(object value)
    {
        if (value is IAsyncDisposable asyncDisposable) asyncDisposable.DisposeAsync().AsTask().GetAwaiter().GetResult();
        else if (value is IDisposable disposable) disposable.Dispose();
    }
    static void Release(long id)
    {
        if (Handles.Remove(id, out var value)) DisposeObject(value);
    }
    static void CloseAll()
    {
        Exception? error = null;
        foreach (long id in Handles.Keys.OrderByDescending(x => x).ToArray()) try { Release(id); } catch (Exception e) { error ??= e; }
        if (error != null) throw error;
    }
    static object? Invoke(string operation, JsonElement args)
    {
        if (operation == "release") { Release(args.GetProperty("id").GetInt64()); return true; }
        if (operation == "shutdown") { CloseAll(); return true; }
        if (!operation.StartsWith("op_", StringComparison.Ordinal) || !int.TryParse(operation.AsSpan(3), out int index) || index < 0 || index >= data!.Operations.Length)
            throw new InvalidOperationException("Unknown managed operation");
        var method = data.Operations[index];
        Type owner = Load(method.Assembly).GetType(method.Owner, true)!;
        Type[] parameters = method.Parameters.Select(p => ResolveType(p.Type)).ToArray();
        object?[] values = method.Parameters.Select((p, i) => Argument(p.Type, args.GetProperty("arg" + i))).ToArray();
        object? result;
        if (method.Kind == "constructor")
        {
            var ctor = owner.GetConstructor(BindingFlags.Public | BindingFlags.Instance, null, parameters, null) ?? throw new MissingMethodException(owner.FullName, ".ctor");
            result = ctor.Invoke(values);
        }
        else
        {
            bool stat = method.Kind == "static";
            var member = owner.GetMethod(method.Name, BindingFlags.Public | BindingFlags.DeclaredOnly | (stat ? BindingFlags.Static : BindingFlags.Instance), null, parameters, null) ?? throw new MissingMethodException(owner.FullName, method.Name);
            if (member.ReturnType != ResolveType(method.Return)) throw new InvalidDataException("Managed implementation does not match the binding return signature");
            result = member.Invoke(stat ? null : GetHandle(args.GetProperty("receiver").GetInt64(), owner), values);
        }
        if (method.Return.Name == "System.Void") return true;
        if (result == null && !method.Return.Nullable && method.Return.Name != "System.Nullable`1") throw new InvalidDataException("Managed API returned unexpected null");
        return IsHandle(method.Return) ? AddHandle(result ?? throw new InvalidDataException("Null managed handle")) : result;
    }
    static byte[] Reply(string operation, JsonElement args)
    {
        try
        {
            object? value = Invoke(operation, args);
            using var output = new BoundedStream();
            JsonSerializer.Serialize(output, new { result = new { value }, fault = (object?)null }, Json);
            return output.ToArray();
        }
        catch (Exception exception)
        {
            Exception failure = exception is TargetInvocationException invocation && invocation.InnerException != null ? invocation.InnerException : exception;
            string code = failure.GetType().FullName ?? "managed_exception";
            string text = failure.Message.Length <= 2048 ? failure.Message : failure.Message[..2048];
            return JsonSerializer.SerializeToUtf8Bytes(new { result = (object?)null, fault = new { code, message = text } }, Json);
        }
    }
    static int Session(string scratch)
    {
        if (!Path.IsPathFullyQualified(scratch) || !Directory.Exists(scratch) || File.GetAttributes(scratch).HasFlag(FileAttributes.ReparsePoint)) return 2;
        string request = Path.Combine(scratch, "request.ready"), response = Path.Combine(scratch, "response.ready"), temporary = Path.Combine(scratch, "response.tmp");
        while (true)
        {
            if (!Directory.Exists(scratch)) return 0;
            if (!File.Exists(request)) { Thread.Sleep(2); continue; }
            if (File.GetAttributes(request).HasFlag(FileAttributes.ReparsePoint)) return 2;
            byte[] bytes;
            using (var stream = new FileStream(request, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                if (stream.Length > Limit + 129) return 8;
                bytes = new byte[stream.Length]; stream.ReadExactly(bytes); if (stream.ReadByte() != -1) return 8;
            }
            File.Delete(request);
            int line = Array.IndexOf(bytes, (byte)'\n');
            if (line <= 0 || line > 128 || bytes.Length - line - 1 > Limit) return 2;
            string operation = new UTF8Encoding(false, true).GetString(bytes, 0, line);
            using var document = JsonDocument.Parse(bytes.AsMemory(line + 1), new JsonDocumentOptions { MaxDepth = 64 });
            byte[] reply = Reply(operation, document.RootElement);
            using (var stream = new FileStream(temporary, FileMode.CreateNew, FileAccess.Write, FileShare.None)) stream.Write(reply);
            File.Move(temporary, response);
            if (operation == "shutdown") return 0;
        }
    }
    public static int Main(string[] args)
    {
        try { if (args.Length != 2 || args[0] != "--session") return 2; Init(); return Session(args[1]); }
        catch (Exception e) { Console.Error.WriteLine(e.Message); return 1; }
        finally { try { CloseAll(); } catch { } }
    }
}
