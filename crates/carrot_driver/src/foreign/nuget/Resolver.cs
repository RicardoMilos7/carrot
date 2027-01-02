// This helper is compiled directly with the pinned SDK compiler, never with package MSBuild inputs.
// It reads NuGet metadata, verifies archives, stages only managed assembly/XML assets, and uses PEReader.
using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text.Json;
using System.Xml;
using System.Xml.Linq;
using NuGet.Frameworks;
using NuGet.Versioning;

internal static class Resolver
{
    internal static readonly JsonSerializerOptions Json = new() { PropertyNamingPolicy = JsonNamingPolicy.CamelCase, PropertyNameCaseInsensitive = true, MaxDepth = 64 };
    private const int PackageLimit = 64 * 1024 * 1024, MetadataLimit = 4 * 1024 * 1024, ExpandedLimit = 128 * 1024 * 1024;
    private const int PackageCount = 128, Attempts = 1024, EdgeLimit = 4096;
    internal sealed record Pin(string Feed, string Sha512, string ReferenceFramework, string RuntimeFramework, string[] ReferenceAssets, string[] RuntimeAssets);
    internal sealed record Artifact(string Package, string Version, string Source, string Sha256, string[] Dependencies, Pin Nuget);
    internal sealed record Request(string Project, string Cache, string Package, string Requirement, string Framework, string[] Feeds,
        string[] Exclusions, string[] Classes, string? TokenEnv, bool Offline, Artifact[] Previous);
    internal sealed record Response(Artifact[] Artifacts, string[] Inputs, string[] Runtime, string[] Reference, string[] RootReference, string[] Notes);
    private sealed record Candidate(string Id, NuGetVersion Version, Feed Feed, string Source);
    private sealed record Edge(string Id, VersionRange Range);
    private sealed record Model(Artifact Artifact, Edge[] Edges, string Archive, string[] Reference, string[] Runtime, string[] Inputs);

    private static string Id(string value)
    {
        if (value.Length is < 1 or > 100 || !char.IsAsciiLetterOrDigit(value[0]) || value.Contains("..") || value.EndsWith('.') ||
            !value.All(c => char.IsAsciiLetterOrDigit(c) || c is '.' or '-' or '_')) throw new InvalidDataException($"Invalid NuGet package ID {value}");
        return value.ToLowerInvariant();
    }
    private static VersionRange Requirement(string value)
    {
        if (string.IsNullOrWhiteSpace(value) || value.Length > 256 || value.Contains('*') || !VersionRange.TryParse(value, out var range) || range.IsFloating)
            throw new InvalidDataException($"Invalid or floating NuGet version requirement '{value}'");
        return range;
    }
    private static NuGetVersion Version(string value)
    {
        if (value.Length > 128 || !NuGetVersion.TryParse(value, out var v) || !v.ToNormalizedString().All(c => char.IsAsciiLetterOrDigit(c) || c is '.' or '-'))
            throw new InvalidDataException("Invalid NuGet release version");
        return v;
    }
    private static string Hex(byte[] value) => Convert.ToHexString(value).ToLowerInvariant();
    private static string Sha256(byte[] b) => Hex(SHA256.HashData(b));
    private static string Sha512(byte[] b) => Hex(SHA512.HashData(b));
    private static bool Within(string root, string path)
    {
        string rel = Path.GetRelativePath(root, path);
        return !Path.IsPathRooted(rel) && rel != ".." && !rel.StartsWith(".." + Path.DirectorySeparatorChar, StringComparison.Ordinal);
    }
    internal static string SafePath(string path)
    {
        if (path.Length is < 1 or > 1024 || path.Any(c => char.IsControl(c) || "\\:<>|\"?*".Contains(c))) throw new InvalidDataException("Unsafe NuGet archive path");
        foreach (var part in path.Split('/'))
        {
            var stem = part.Split('.')[0].ToUpperInvariant();
            if (part.Length == 0 || part is "." or ".." || part.EndsWith('.') || part.EndsWith(' ') ||
                stem is "CON" or "PRN" or "AUX" or "NUL" or "CONIN$" or "CONOUT$" ||
                (stem.Length == 4 && (stem.StartsWith("COM") || stem.StartsWith("LPT")) && "0123456789¹²³".Contains(stem[3])))
                throw new InvalidDataException($"Unsafe NuGet archive member {path}");
        }
        return path;
    }
    private static void Plain(string path, bool directory)
    {
        var attributes = File.GetAttributes(path);
        if (attributes.HasFlag(FileAttributes.ReparsePoint) || attributes.HasFlag(FileAttributes.Directory) != directory)
            throw new InvalidDataException($"NuGet path is not a plain {(directory ? "directory" : "file")}: {path}");
    }
    private static string SafeLocal(string root, string relative, bool file, bool create = false)
    {
        Plain(root, true);
        var parts = SafePath(relative).Split('/');
        var path = root;
        for (int i = 0; i < parts.Length; ++i)
        {
            path = Path.Combine(path, parts[i]);
            bool dir = i != parts.Length - 1 || !file;
            if (dir && create) Directory.CreateDirectory(path);
            if (dir || File.Exists(path) || Directory.Exists(path)) Plain(path, dir);
        }
        if (!Within(root, Path.GetFullPath(path))) throw new InvalidDataException("NuGet path escaped its root");
        return path;
    }
    private static byte[] ReadFile(string path, int max)
    {
        Plain(path, false);
        using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        return Read(stream, max);
    }
    private static byte[] Read(Stream stream, int max)
    {
        using var output = new MemoryStream();
        byte[] chunk = new byte[32768];
        while (true)
        {
            int n = stream.Read(chunk, 0, Math.Min(chunk.Length, max + 1 - (int)output.Length));
            if (n == 0) return output.ToArray();
            output.Write(chunk, 0, n);
            if (output.Length > max) throw new InvalidDataException($"NuGet input exceeds {max} bytes");
        }
    }
    private static void Write(string path, byte[] bytes)
    {
        if (File.Exists(path))
        {
            Plain(path, false);
            if (ReadFile(path, bytes.Length).AsSpan().SequenceEqual(bytes)) return;
            throw new InvalidDataException($"Changed NuGet cache asset: {path}");
        }
        var tmp = path + ".tmp-" + Guid.NewGuid().ToString("N");
        try { using (var stream = new FileStream(tmp, FileMode.CreateNew, FileAccess.Write, FileShare.None)) stream.Write(bytes); File.Move(tmp, path); }
        finally { if (File.Exists(tmp)) File.Delete(tmp); }
    }
    private static XDocument Xml(byte[] data)
    {
        using var reader = XmlReader.Create(new MemoryStream(data), new XmlReaderSettings { DtdProcessing = DtdProcessing.Prohibit, XmlResolver = null, MaxCharactersInDocument = MetadataLimit, MaxCharactersFromEntities = 0 });
        var result = XDocument.Load(reader, LoadOptions.SetLineInfo);
        if (result.Descendants().Take(32769).Count() > 32768 || result.Descendants().Any(x => x.Ancestors().Take(65).Count() > 64))
            throw new InvalidDataException("NuGet metadata XML exceeds shape bounds");
        return result;
    }
    private static IEnumerable<XElement> Children(XElement element, string name) => element.Elements().Where(e => e.Name.LocalName == name);
    private static XElement? Child(XElement element, string name) => Children(element, name).SingleOrDefault();
    private static string Attribute(XElement e, string name) => e.Attributes().SingleOrDefault(a => a.Name.LocalName == name)?.Value ?? "";
    private static NuGetFramework Framework(string raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return NuGetFramework.AnyFramework;
        var value = raw.Contains(',') || raw.StartsWith('.') ? NuGetFramework.Parse(raw) : NuGetFramework.ParseFolder(raw);
        if (value.IsUnsupported || value.HasPlatform) throw new InvalidDataException($"Unsupported NuGet target framework '{raw}'");
        return value;
    }
    private static NuGetFramework? Nearest(NuGetFramework target, IEnumerable<NuGetFramework> values) => new FrameworkReducer().GetNearest(target, values);

    private sealed class Feed
    {
        internal readonly string Identity;
        private readonly string? root;
        private readonly Uri? index;
        private readonly string? token;
        private Uri? flat, registration;
        private readonly HttpClient http = new(new HttpClientHandler { AllowAutoRedirect = false, AutomaticDecompression = DecompressionMethods.GZip | DecompressionMethods.Deflate }) { Timeout = TimeSpan.FromSeconds(25) };
        internal Feed(string raw, string project, string? token)
        {
            if (Uri.TryCreate(raw, UriKind.Absolute, out var uri) && uri.Scheme == "https")
            {
                ValidateUrl(uri); index = uri; Identity = uri.AbsoluteUri; this.token = token; return;
            }
            if (raw.Contains("://") && !(uri?.IsFile ?? false)) throw new InvalidDataException("NuGet feed must be explicit HTTPS or a local directory");
            root = Path.GetFullPath(uri?.IsFile == true ? uri.LocalPath : raw, project);
            Plain(root, true);
            Identity = new Uri(root + Path.DirectorySeparatorChar).AbsoluteUri;
        }
        internal static void ValidateUrl(Uri uri)
        {
            if (uri.Scheme != "https" || !string.IsNullOrEmpty(uri.UserInfo) || !string.IsNullOrEmpty(uri.Fragment) || !string.IsNullOrEmpty(uri.Query) || string.IsNullOrEmpty(uri.Host))
                throw new InvalidDataException("Invalid HTTPS NuGet feed/artifact URL");
        }
        private byte[]? Get(Uri address, int limit)
        {
            ValidateUrl(address);
            using var request = new HttpRequestMessage(HttpMethod.Get, address);
            // Authentication is scoped to the precise configured feed authority, never a CDN or redirect.
            if (token != null && index != null && index.Authority == address.Authority)
                request.Headers.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue("Bearer", token);
            using var response = http.Send(request, HttpCompletionOption.ResponseHeadersRead);
            if (response.StatusCode == HttpStatusCode.NotFound) return null;
            if (!response.IsSuccessStatusCode || response.Content.Headers.ContentLength > limit)
                throw new InvalidDataException($"NuGet HTTPS fetch failed ({(int)response.StatusCode}): {address.GetLeftPart(UriPartial.Path)}");
            using var stream = response.Content.ReadAsStream();
            return Read(stream, limit);
        }
        private Uri Flat()
        {
            if (flat != null) return flat;
            var bytes = Get(index!, MetadataLimit) ?? throw new InvalidDataException("NuGet service index not found");
            using var doc = JsonDocument.Parse(bytes);
            var resources = doc.RootElement.GetProperty("resources").EnumerateArray().ToArray();
            if (resources.Length > 1024) throw new InvalidDataException("Oversized NuGet service index");
            foreach (var entry in resources)
            {
                var type = entry.GetProperty("@type");
                string[] tags = type.ValueKind == JsonValueKind.String ? new[]{type.GetString()!} : type.EnumerateArray().Select(v => v.GetString()!).ToArray();
                var uri = new Uri(entry.GetProperty("@id").GetString()!);
                if (tags.Any(t => t.StartsWith("PackageBaseAddress/")) && flat == null) {
                    ValidateUrl(uri); flat = new Uri(uri.AbsoluteUri.TrimEnd('/') + "/");
                }
                if (tags.Any(t => t.StartsWith("RegistrationsBaseUrl")) && (registration == null || tags.Contains("RegistrationsBaseUrl/3.6.0"))) {
                    ValidateUrl(uri); registration = new Uri(uri.AbsoluteUri.TrimEnd('/') + "/");
                }
            }
            return flat ?? throw new InvalidDataException("NuGet service index has no PackageBaseAddress resource");
        }
        private string CatalogHash(Candidate candidate, Uri archive)
        {
            if (registration == null) throw new InvalidDataException("NuGet feed has no SHA-512 hash or registration resource");
            var version = candidate.Version.ToNormalizedString().ToLowerInvariant();
            using var leaf = JsonDocument.Parse(Get(new Uri(registration, $"{candidate.Id}/{version}.json"), MetadataLimit) ?? throw new InvalidDataException("NuGet registration leaf not found"));
            var record = leaf.RootElement;
            if (record.GetProperty("packageContent").GetString() != archive.AbsoluteUri) throw new InvalidDataException("NuGet registration package content differs from selected artifact");
            var catalog = record.GetProperty("catalogEntry");
            using var document = catalog.ValueKind == JsonValueKind.String ? JsonDocument.Parse(Get(new Uri(catalog.GetString()!), MetadataLimit) ?? throw new InvalidDataException("NuGet catalog entry not found")) : JsonDocument.Parse(catalog.GetRawText());
            var metadata = document.RootElement;
            if (Id(metadata.GetProperty("id").GetString()!) != candidate.Id || Version(metadata.GetProperty("version").GetString()!) != candidate.Version || !string.Equals(metadata.GetProperty("packageHashAlgorithm").GetString(), "SHA512", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("NuGet catalog identity or hash algorithm mismatch");
            return metadata.GetProperty("packageHash").GetString() ?? throw new InvalidDataException("NuGet catalog missing package hash");
        }
        internal IEnumerable<Candidate> Candidates(string id, bool offline)
        {
            if (root != null)
            {
                // A flat folder of nupkg files or NuGet's hierarchical local feed layout, both without executing restore.
                foreach (var file in Directory.EnumerateFiles(root, "*.nupkg").Take(8193).OrderBy(x => x, StringComparer.Ordinal))
                {
                    var name = Path.GetFileName(file);
                    if (!name.StartsWith(id + ".", StringComparison.OrdinalIgnoreCase) || !NuGetVersion.TryParse(name[(id.Length + 1)..^6], out var version)) continue;
                    Plain(file, false);
                    yield return new Candidate(id, Version(version.ToNormalizedString()), this, new Uri(file).AbsoluteUri);
                }
                var idDir = Path.Combine(root, id);
                if (!Directory.Exists(idDir)) yield break;
                Plain(idDir, true);
                foreach (var folder in Directory.EnumerateDirectories(idDir).Take(8193).OrderBy(x => x, StringComparer.Ordinal))
                {
                    if (!NuGetVersion.TryParse(Path.GetFileName(folder), out var version)) continue;
                    Plain(folder, true);
                    var file = Path.Combine(folder, $"{id}.{version.ToNormalizedString().ToLowerInvariant()}.nupkg");
                    if (File.Exists(file)) { Plain(file, false); yield return new Candidate(id, Version(version.ToNormalizedString()), this, new Uri(file).AbsoluteUri); }
                }
                yield break;
            }
            if (offline) yield break;
            var baseUri = Flat();
            var bytes = Get(new Uri(baseUri, id + "/index.json"), MetadataLimit);
            if (bytes == null) yield break;
            using var doc = JsonDocument.Parse(bytes);
            foreach (var entry in doc.RootElement.GetProperty("versions").EnumerateArray().Take(8193))
            {
                var v = Version(entry.GetString()!);
                var version = v.ToNormalizedString().ToLowerInvariant();
                yield return new Candidate(id, v, this, new Uri(baseUri, $"{id}/{version}/{id}.{version}.nupkg").AbsoluteUri);
            }
        }
        internal byte[] Fetch(Candidate candidate, bool offline, out string? advertised)
        {
            var uri = new Uri(candidate.Source);
            advertised = null;
            if (root != null)
            {
                if (!uri.IsFile || !Within(root, uri.LocalPath)) throw new InvalidDataException("Pinned package escapes NuGet local feed");
                var relative = Path.GetRelativePath(root, uri.LocalPath).Replace(Path.DirectorySeparatorChar, '/');
                var file = SafeLocal(root, relative, true);
                if (File.Exists(file + ".sha512")) advertised = System.Text.Encoding.ASCII.GetString(ReadFile(file + ".sha512", 1024)).Trim();
                return ReadFile(file, PackageLimit);
            }
            if (offline) throw new InvalidDataException($"Offline NuGet cache miss for {candidate.Id} {candidate.Version}");
            var baseUri = Flat();
            if (!uri.AbsoluteUri.StartsWith(baseUri.AbsoluteUri, StringComparison.Ordinal) || uri.AbsoluteUri != new Uri(baseUri, $"{candidate.Id}/{candidate.Version.ToNormalizedString().ToLowerInvariant()}/{candidate.Id}.{candidate.Version.ToNormalizedString().ToLowerInvariant()}.nupkg").AbsoluteUri)
                throw new InvalidDataException("Pinned package escapes NuGet feed");
            var hash = Get(new Uri(uri.AbsoluteUri + ".sha512"), 1024);
            advertised = hash == null ? CatalogHash(candidate, uri) : System.Text.Encoding.ASCII.GetString(hash).Trim();
            return Get(uri, PackageLimit) ?? throw new InvalidDataException("NuGet package not found");
        }
    }

    private sealed class Graph
    {
        private readonly Request request;
        private readonly NuGetFramework target;
        private readonly Dictionary<string, Feed> feeds;
        private readonly Dictionary<string, Artifact> prior;
        private readonly HashSet<string> exclusions;
        private readonly Dictionary<string, List<Candidate>> candidates = new(StringComparer.Ordinal);
        private readonly Dictionary<string, Model> models = new(StringComparer.Ordinal);
        private readonly HashSet<string> notes = new(StringComparer.Ordinal);
        private int attempts, bytesRead;
        internal Graph(Request request)
        {
            this.request = request; Plain(request.Cache, true);
            target = Framework(request.Framework);
            if (target.IsAny || !DefaultCompatibilityProvider.Instance.IsCompatible(NuGetFramework.ParseFolder("net8.0"), target))
                throw new InvalidDataException("NuGet framework must be a portable framework supported by the .NET 8 host");
            if (request.Feeds.Length is < 1 or > 8) throw new InvalidDataException("Configure one to eight NuGet feeds");
            feeds = request.Feeds.Select(f => new Feed(f, request.Project, request.TokenEnv == null ? null : Environment.GetEnvironmentVariable(request.TokenEnv))).ToDictionary(f => f.Identity, StringComparer.Ordinal);
            prior = request.Previous.ToDictionary(a => Id(a.Package), StringComparer.Ordinal);
            exclusions = request.Exclusions.Select(Id).ToHashSet(StringComparer.Ordinal);
            if (exclusions.Contains(Id(request.Package))) throw new InvalidDataException("Cannot exclude the declared NuGet root package");
        }
        private List<Candidate> Candidates(string id)
        {
            if (candidates.TryGetValue(id, out var have)) return have;
            if (prior.Count != 0)
            {
                if (!prior.TryGetValue(id, out var pin) || !feeds.TryGetValue(pin.Nuget.Feed, out var feed)) throw new InvalidDataException($"Missing/invalid NuGet locked package {id}");
                have = new() { new Candidate(id, Version(pin.Version), feed, pin.Source) };
            }
            else
            {
                have = feeds.Values.SelectMany(feed => feed.Candidates(id, request.Offline)).Take(8193).OrderBy(c => c.Version, VersionComparer.VersionRelease).ToList();
                if (have.Count > 8192) throw new InvalidDataException($"Too many releases of {id}");
                // First configured feed supplies a release; do not silently substitute a different feed's bytes.
                have = have.GroupBy(c => c.Version.ToNormalizedString(), StringComparer.OrdinalIgnoreCase).Select(g => g.First()).ToList();
            }
            candidates.Add(id, have); return have;
        }
        private Model ReadModel(Candidate candidate)
        {
            string key = candidate.Source;
            if (models.TryGetValue(key, out var model)) return model;
            if (++attempts > Attempts) throw new InvalidDataException("NuGet resolution exceeded its attempt budget");
            Artifact? existing = prior.GetValueOrDefault(candidate.Id);
            string archiveDir = SafeLocal(request.Cache, "archives", false, true);
            string archive = existing == null ? "" : SafeLocal(archiveDir, existing.Sha256 + ".nupkg", true);
            byte[] data;
            string? advertised = null;
            if (archive.Length != 0 && File.Exists(archive)) data = ReadFile(archive, PackageLimit);
            else data = candidate.Feed.Fetch(candidate, request.Offline, out advertised);
            bytesRead = checked(bytesRead + data.Length);
            if (bytesRead > 512 * 1024 * 1024) throw new InvalidDataException("NuGet resolution exceeds 512 MiB input budget");
            var sha256 = Sha256(data); var sha512 = Sha512(data);
            if (existing != null && (existing.Sha256 != sha256 || existing.Nuget.Sha512 != sha512))
                throw new InvalidDataException($"NuGet hash mismatch for {candidate.Id} {candidate.Version}");
            if (advertised != null && !CryptographicOperations.FixedTimeEquals(Convert.FromBase64String(advertised), SHA512.HashData(data)))
                throw new InvalidDataException($"NuGet SHA-512 hash mismatch for {candidate.Id} {candidate.Version}");
            archive = SafeLocal(archiveDir, sha256 + ".nupkg", true);
            Write(archive, data);
            using var zip = new ZipArchive(new MemoryStream(data), ZipArchiveMode.Read);
            if (zip.Entries.Count > 8192) throw new InvalidDataException("Too many NuGet archive members");
            long expanded = 0;
            var entries = new Dictionary<string, ZipArchiveEntry>(StringComparer.OrdinalIgnoreCase);
            foreach (var item in zip.Entries)
            {
                var name = item.FullName; bool dir = name.EndsWith('/');
                var trimmed = SafePath(dir ? name[..^1] : name);
                int kind = (item.ExternalAttributes >> 16) & 0xF000;
                if (kind != 0 && kind != (dir ? 0x4000 : 0x8000)) throw new InvalidDataException("Nonregular NuGet archive member");
                if (!entries.TryAdd(trimmed, item)) throw new InvalidDataException($"Duplicate NuGet archive member {trimmed}");
                expanded = checked(expanded + item.Length);
                if (item.Length > PackageLimit || expanded > ExpandedLimit || dir && item.Length != 0) throw new InvalidDataException("NuGet expanded archive exceeds limits");
            }
            var spec = entries.Values.Where(e => !e.FullName.Contains('/') && e.FullName.EndsWith(".nuspec", StringComparison.OrdinalIgnoreCase)).SingleOrDefault() ?? throw new InvalidDataException("NuGet archive must have exactly one root nuspec");
            byte[] specData; using (var stream = spec.Open()) specData = Read(stream, MetadataLimit);
            var package = Xml(specData).Root ?? throw new InvalidDataException("Missing nuspec root");
            if (package.Name.LocalName != "package") throw new InvalidDataException("Invalid nuspec root");
            var metadata = Child(package, "metadata") ?? throw new InvalidDataException("Missing nuspec metadata");
            if (Id(Child(metadata, "id")?.Value ?? "") != candidate.Id || Version(Child(metadata, "version")?.Value ?? "") != candidate.Version) throw new InvalidDataException("NuGet nuspec identity does not match candidate");
            var edges = Dependencies(metadata);
            var (referenceFramework, referenceAssets) = Assets(entries, "ref");
            var (runtimeFramework, runtimeAssets) = Assets(entries, "lib");
            if (referenceAssets.Length == 0) { referenceFramework = runtimeFramework; referenceAssets = runtimeAssets; }
            if (runtimeAssets.Length == 0 && (referenceAssets.Length != 0 || entries.Keys.Any(p => p.StartsWith("runtimes/", StringComparison.OrdinalIgnoreCase) || p.StartsWith("native/", StringComparison.OrdinalIgnoreCase))))
                throw new InvalidDataException($"{candidate.Id} has only reference/native/RID-specific or incompatible runtime assets for {request.Framework}");
            if (runtimeAssets.Length == 0 && (candidate.Id == Id(request.Package) || edges.Length == 0))
                throw new InvalidDataException($"{candidate.Id} has no compatible managed lib assets for {request.Framework}");
            if (entries.Keys.Any(p => p.StartsWith("runtimes/", StringComparison.OrdinalIgnoreCase))) notes.Add($"{candidate.Id}: skipped RID-specific/native assets");
            if (entries.Keys.Any(p => p.StartsWith("build/", StringComparison.OrdinalIgnoreCase) || p.StartsWith("buildTransitive/", StringComparison.OrdinalIgnoreCase) || p.StartsWith("analyzers/", StringComparison.OrdinalIgnoreCase) || p.StartsWith("tools/", StringComparison.OrdinalIgnoreCase)))
                notes.Add($"{candidate.Id}: package build/analyzer/tool assets were not staged or executed");
            var assetDir = SafeLocal(request.Cache, "assets/" + sha256, false, true);
            var paths = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var name in referenceAssets.Concat(runtimeAssets).Distinct(StringComparer.OrdinalIgnoreCase))
            {
                var entry = entries[name];
                if (entry.Length > PackageLimit) throw new InvalidDataException("NuGet assembly exceeds limit");
                string[] segments = SafePath(entry.FullName).Split('/');
                if (segments.Length != 3) throw new InvalidDataException("Unexpected managed asset path");
                SafeLocal(assetDir, segments[0] + "/" + segments[1], false, true);
                string output = SafeLocal(assetDir, entry.FullName, true);
                byte[] contents; using (var stream = entry.Open()) contents = Read(stream, PackageLimit);
                Write(output, contents); paths.Add(name, output);
                string xml = Path.ChangeExtension(entry.FullName, ".xml").Replace('\\', '/');
                if (entries.TryGetValue(xml, out var doc) && doc.Length <= MetadataLimit)
                {
                    byte[] documentation; using (var stream = doc.Open()) documentation = Read(stream, MetadataLimit);
                    var outputDoc = SafeLocal(assetDir, doc.FullName, true); Write(outputDoc, documentation); paths.TryAdd(doc.FullName, outputDoc);
                }
            }
            var pin = new Pin(candidate.Feed.Identity, sha512, referenceFramework, runtimeFramework, referenceAssets, runtimeAssets);
            var artifact = new Artifact(candidate.Id, candidate.Version.ToNormalizedString(), candidate.Source, sha256, edges.Select(e => e.Id).Distinct().OrderBy(x => x, StringComparer.Ordinal).ToArray(), pin);
            if (existing != null && JsonSerializer.Serialize(artifact, Json) != JsonSerializer.Serialize(existing, Json)) throw new InvalidDataException($"NuGet package metadata or selected assets changed for {candidate.Id}");
            model = new Model(artifact, edges, archive, referenceAssets.Select(a => paths[a]).ToArray(), runtimeAssets.Select(a => paths[a]).ToArray(), paths.Values.Append(archive).Distinct().OrderBy(x => x, StringComparer.Ordinal).ToArray());
            models.Add(key, model); return model;
        }
        private (string Framework, string[] Assets) Assets(Dictionary<string, ZipArchiveEntry> entries, string prefix)
        {
            var groups = new Dictionary<NuGetFramework, List<string>>(NuGetFramework.Comparer);
            foreach (var name in entries.Keys.OrderBy(x => x, StringComparer.Ordinal))
            {
                string[] parts = name.Split('/'); if (parts.Length != 3 || !parts[0].Equals(prefix, StringComparison.OrdinalIgnoreCase)) continue;
                if (!parts[2].EndsWith(".dll", StringComparison.OrdinalIgnoreCase) && parts[2] != "_._") continue;
                NuGetFramework tfm;
                try { tfm = Framework(parts[1]); } catch (InvalidDataException) { continue; }
                if (!groups.TryGetValue(tfm, out var files)) groups.Add(tfm, files = new());
                if (parts[2] != "_._") files.Add(name);
            }
            var nearest = Nearest(target, groups.Keys);
            return nearest == null ? ("none", Array.Empty<string>()) : (nearest.GetShortFolderName(), groups[nearest].ToArray());
        }
        private Edge[] Dependencies(XElement metadata)
        {
            var deps = Child(metadata, "dependencies"); if (deps == null) return Array.Empty<Edge>();
            var direct = Children(deps, "dependency").ToArray();
            var groups = Children(deps, "group").GroupBy(x => Framework(Attribute(x, "targetFramework")), NuGetFramework.Comparer).ToDictionary(g => g.Key, g => g.SelectMany(x => Children(x, "dependency")).ToArray(), NuGetFramework.Comparer);
            if (direct.Length != 0) groups.Add(NuGetFramework.AnyFramework, direct);
            var chosen = Nearest(target, groups.Keys); if (chosen == null) return Array.Empty<Edge>();
            var result = new List<Edge>();
            foreach (var item in groups[chosen])
            {
                var id = Id(Attribute(item, "id")); if (exclusions.Contains(id)) continue;
                var exclude = Attribute(item, "exclude").Split(',', ';').Select(x => x.Trim().ToLowerInvariant()).ToHashSet();
                var include = Attribute(item, "include").Split(',', ';').Select(x => x.Trim().ToLowerInvariant()).ToHashSet();
                var privateAssets = Attribute(item, "privateAssets").Split(',', ';').Select(x => x.Trim().ToLowerInvariant()).ToHashSet();
                bool compile = !exclude.Contains("all") && !exclude.Contains("compile") && (include.SetEquals(new[] { "" }) || include.Contains("all") || include.Contains("compile"));
                bool runtime = !exclude.Contains("all") && !exclude.Contains("runtime") && (include.SetEquals(new[] { "" }) || include.Contains("all") || include.Contains("runtime"));
                if (!compile && !runtime) continue;
                if (privateAssets.Contains("all")) { notes.Add($"{id}: private dependency is not exposed as a root binding"); }
                if (compile != runtime) throw new InvalidDataException($"Dependency {id} needs asymmetric compile/runtime assets, unsupported by this first managed bridge");
                var range = Attribute(item, "version");
                result.Add(new Edge(id, Requirement(range.Length == 0 ? "(,)" : range)));
            }
            if (result.Count > EdgeLimit) throw new InvalidDataException("NuGet dependency edge limit exceeded");
            return result.OrderBy(e => e.Id, StringComparer.Ordinal).ToArray();
        }
        private bool Solve(SortedDictionary<string, List<VersionRange>> requirements, SortedDictionary<string, Model> chosen)
        {
            if (requirements.Count > PackageCount || requirements.Values.Sum(x => x.Count) > EdgeLimit) throw new InvalidDataException("NuGet graph limit exceeded");
            foreach (var (id, model) in chosen) if (!requirements[id].All(r => r.Satisfies(Version(model.Artifact.Version)))) return false;
            string? next = requirements.Keys.FirstOrDefault(id => !chosen.ContainsKey(id)); if (next == null) return true;
            var ranges = requirements[next]; bool prerelease = ranges.Any(r => r.MinVersion?.IsPrerelease == true || r.MaxVersion?.IsPrerelease == true);
            foreach (var candidate in Candidates(next).Where(c => (!c.Version.IsPrerelease || prerelease) && ranges.All(r => r.Satisfies(c.Version))))
            {
                if (++attempts > Attempts) throw new InvalidDataException("NuGet graph search limit exceeded");
                var model = ReadModel(candidate); chosen.Add(next, model);
                var branch = new SortedDictionary<string, List<VersionRange>>(requirements.ToDictionary(p => p.Key, p => p.Value.ToList()), StringComparer.Ordinal);
                foreach (var edge in model.Edges) { if (!branch.TryGetValue(edge.Id, out var list)) branch.Add(edge.Id, list = new()); list.Add(edge.Range); }
                if (Solve(branch, chosen)) return true;
                chosen.Remove(next);
            }
            return false;
        }
        internal Response Resolve()
        {
            var root = Id(request.Package);
            var chosen = new SortedDictionary<string, Model>(StringComparer.Ordinal);
            var requirements = new SortedDictionary<string, List<VersionRange>>(StringComparer.Ordinal) { [root] = new() { Requirement(request.Requirement) } };
            if (!Solve(requirements, chosen)) throw new InvalidDataException($"No compatible NuGet graph for {request.Package} {request.Requirement}{(request.Offline ? " (offline cache/local feed)" : "")}");
            if (prior.Count != 0 && !prior.Keys.ToHashSet().SetEquals(chosen.Keys)) throw new InvalidDataException("NuGet pinned graph is stale");
            return new Response(chosen.Values.Select(x => x.Artifact).ToArray(), chosen.Values.SelectMany(x => x.Inputs).Distinct().OrderBy(x => x, StringComparer.Ordinal).ToArray(), chosen.Values.SelectMany(x => x.Runtime).ToArray(), chosen.Values.SelectMany(x => x.Reference).ToArray(), chosen[root].Reference, notes.OrderBy(x => x, StringComparer.Ordinal).ToArray());
        }
    }
    internal static int Main(string[] args)
    {
        try
        {
            if (args.Length != 2) throw new InvalidDataException("Expected request and response path");
            var request = JsonSerializer.Deserialize<Request>(ReadFile(args[0], MetadataLimit), Json) ?? throw new InvalidDataException("Missing NuGet request");
            var result = new Graph(request).Resolve();
            var api = Metadata.Scan(result.RootReference, result.Reference, request.Classes);
            var envelope = new { result.Artifacts, result.Inputs, result.Runtime, result.Reference, result.Notes, api.Types, api.Operations, skipped = api.Skipped };
            var output = JsonSerializer.SerializeToUtf8Bytes(envelope, Json);
            if (output.Length > MetadataLimit) throw new InvalidDataException("NuGet metadata result exceeds limit");
            Write(args[1], output);
            return 0;
        }
        catch (Exception e) { Console.Error.WriteLine(e.Message); return 1; }
    }
}
