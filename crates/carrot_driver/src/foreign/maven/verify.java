import java.io.ByteArrayInputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.jar.Attributes;
import java.util.jar.JarFile;
import java.util.jar.Manifest;

// Inspect only metadata; the process class path contains none of the archives being checked.
class CarrotMavenVerify {
    public static void main(String[] args) throws Exception {
        for (String line : Files.readAllLines(Path.of(args[0]))) {
            try (var jar = new JarFile(Path.of(line).toFile(), false)) {
                var entry = jar.getJarEntry(JarFile.MANIFEST_NAME);
                if (entry == null) continue;
                try (var input = jar.getInputStream(entry)) {
                    byte[] data = input.readNBytes(65_537);
                    if (data.length > 65_536) throw new IllegalArgumentException("oversized JAR manifest: " + line);
                    Manifest manifest = new Manifest(new ByteArrayInputStream(data));
                    if (manifest.getMainAttributes().containsKey(Attributes.Name.CLASS_PATH))
                        throw new IllegalArgumentException("JAR manifest declares an unpinned Class-Path: " + line);
                }
            }
        }
    }
}
