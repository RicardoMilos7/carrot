use super::*;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "carrot-maven-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn repository(&self) -> PathBuf {
        self.0.join("mirror")
    }

    fn publish(&self, artifact: &Coordinate, kind: &str, data: &[u8], sidecar: bool) {
        let path = self.repository().join(artifact.file(kind));
        atomic_write(&path, data).unwrap();
        if sidecar {
            atomic_write(&path.with_extension(format!("{kind}.sha256")), carrot_sha256::hex(data).as_bytes()).unwrap();
        }
    }

    fn define(&self, name: &str, version: &str, pom: &str) -> Coordinate {
        let artifact = Coordinate::new("demo", name, version, "").unwrap();
        self.publish(&artifact, "pom", format!("<project>{pom}</project>").as_bytes(), true);
        self.publish(&artifact, "jar", artifact.display().as_bytes(), true);
        artifact
    }

    fn resolve<'a, 'cx>(&self, cx: &'a Context<'cx>) -> Resolve<'a, 'cx> {
        Resolve {
            cx,
            repository: Repository::parse("mirror", &self.0).unwrap(),
            cache: self.0.join("cache"),
            inputs: BTreeSet::new(),
            artifacts: BTreeMap::new(),
            models: BTreeMap::new(),
            stack: BTreeSet::new(),
            cached_paths: BTreeMap::new(),
            reviewed: BTreeMap::new(),
        }
    }

    fn context<'a>(&'a self, previous: &'a [Artifact]) -> Context<'a> {
        Context {
            project: &self.0,
            cache: &self.0,
            target: "x86_64-unknown-linux-gnu",
            offline: true,
            locked: !previous.is_empty(),
            previous,
            rust_toolchain: None,
            generate_rust: false,
            generate_swift: false,
            build: false,
            release: false,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn parent_bom_nearest_wins_exclusions_optional_and_profiles_are_static() {
    let f = Fixture::new();
    f.define("parent", "1", "<packaging>pom</packaging><properties><branch.version>2</branch.version></properties>");
    f.define(
        "bom",
        "1",
        "<packaging>pom</packaging><dependencyManagement><dependencies>
          <dependency><groupId>demo</groupId><artifactId>branch</artifactId><version>2</version></dependency>
        </dependencies></dependencyManagement>",
    );
    let root = f.define("root", "1", "
      <parent><groupId>demo</groupId><artifactId>parent</artifactId><version>1</version></parent>
      <dependencyManagement><dependencies>
        <dependency><groupId>demo</groupId><artifactId>bom</artifactId><version>1</version><scope>import</scope><type>pom</type></dependency>
      </dependencies></dependencyManagement>
      <profiles><profile><id>unsafe</id><activation><activeByDefault>true</activeByDefault></activation>
        <dependencies><dependency><groupId>demo</groupId><artifactId>never</artifactId><version>1</version></dependency></dependencies></profile></profiles>
      <build><plugins><plugin><artifactId>ignored</artifactId><version>invalid</version></plugin></plugins></build>
      <dependencies>
        <dependency><groupId>demo</groupId><artifactId>branch</artifactId><exclusions>
          <exclusion><groupId>demo</groupId><artifactId>excluded</artifactId></exclusion>
        </exclusions></dependency>
        <dependency><groupId>demo</groupId><artifactId>direct</artifactId><version>${branch.version}</version></dependency>
        <dependency><groupId>demo</groupId><artifactId>missing</artifactId><scope>test</scope></dependency>
        <dependency><groupId>demo</groupId><artifactId>optional</artifactId><optional>true</optional></dependency>
      </dependencies>");
    f.define("branch", "2", "<dependencies>
      <dependency><groupId>demo</groupId><artifactId>direct</artifactId><version>1</version></dependency>
      <dependency><groupId>demo</groupId><artifactId>excluded</artifactId><version>1</version></dependency>
      <dependency><groupId>demo</groupId><artifactId>leaf</artifactId><version>1</version><scope>runtime</scope></dependency>
      </dependencies>");
    f.define("direct", "2", "");
    f.define("leaf", "1", "");
    let ctx = f.context(&[]);
    let mut resolver = f.resolve(&ctx);
    let paths = resolver.graph(root.clone(), None, BTreeSet::new()).unwrap();
    let jars = paths.iter().map(|p| fs::read_to_string(p).unwrap()).collect::<Vec<_>>();
    assert_eq!(jars, ["demo:root:1", "demo:branch:2", "demo:direct:2", "demo:leaf:1"]);
    assert_eq!(resolver.artifacts.len(), 10);
    let artifact = &resolver.artifacts[&resolver.repository.source(&root.file("pom"))];
    assert_eq!(artifact.dependencies, ["demo:bom:1@pom", "demo:parent:1@pom"]);
    let graph: Vec<_> = resolver.artifacts.into_values().collect();
    let ctx = f.context(&graph);
    assert_eq!(f.resolve(&ctx).graph(root, None, BTreeSet::new()).unwrap(), paths);
}

#[test]
fn pinned_cache_tamper_missing_sidecar_and_reviewed_pins_are_distinct() {
    let f = Fixture::new();
    let root = f.define("root", "1", "");
    let j = root.file("jar");
    fs::remove_file(f.repository().join(format!("{j}.sha256"))).unwrap();
    let ctxt = f.context(&[]);
    let mut resolver = f.resolve(&ctxt);
    assert!(resolver.graph(root.clone(), None, BTreeSet::new()).unwrap_err().contains("reviewed digest"));
    let digest = carrot_sha256::hex(root.display().as_bytes());
    assert!(reviewed_checksums(&[format!("../x.jar={digest}")]).is_err());
    assert!(reviewed_checksums(&[format!("{j}={digest}"), format!("{j}={digest}")]).is_err());
    let mut resolver = f.resolve(&ctxt);
    resolver.reviewed = reviewed_checksums(&[format!("{j}={digest}")]).unwrap();
    let paths = resolver.graph(root.clone(), None, BTreeSet::new()).unwrap();
    let graph: Vec<_> = resolver.artifacts.into_values().collect();
    fs::write(&paths[0], b"tampered").unwrap();
    let ctxt = f.context(&graph);
    let mut resolver = f.resolve(&ctxt);
    assert!(resolver.graph(root, None, BTreeSet::new()).unwrap_err().contains("SHA-256 mismatch"));
}

#[test]
fn explicit_runtime_variant_reads_the_hash_and_never_uses_an_external_module() {
    let f = Fixture::new();
    let root = f.define("root", "1", "");
    f.define("runtime", "1", "");
    let jar = "demo:root:1";
    let digest = carrot_sha256::hex(jar.as_bytes());
    let metadata = format!(
        r#"{{
      "formatVersion":"1.1",
      "variants":[
        {{"name":"javascript","attributes":{{"org.gradle.usage":"java-runtime","org.jetbrains.kotlin.platform.type":"js"}},
          "available-at":{{"url":"https://ignored.invalid"}}}},
        {{"name":"jvm","attributes":{{"org.gradle.usage":"java-runtime","org.jetbrains.kotlin.platform.type":"jvm"}},
          "files":[{{"name":"root-1.jar","sha256":"{digest}"}}],
          "dependencies":[{{"group":"demo","module":"runtime","version":{{"requires":"1"}}}}]}}
      ]
    }}"#
    );
    f.publish(&root, "module", metadata.as_bytes(), true);
    fs::remove_file(f.repository().join(format!("{}.sha256", root.file("jar")))).unwrap();
    let ctxt = f.context(&[]);
    let mut none = f.resolve(&ctxt);
    assert_eq!(none.graph(root.clone(), None, BTreeSet::new()).unwrap().len(), 1);
    let mut jvm = f.resolve(&ctxt);
    assert_eq!(jvm.graph(root.clone(), Some("jvm"), BTreeSet::new()).unwrap().len(), 2);
    let mut js = f.resolve(&ctxt);
    assert!(js.graph(root, Some("javascript"), BTreeSet::new()).unwrap_err().contains("unsupported"));
}

#[test]
fn exact_coordinates_and_cycles_are_refused_before_any_runtime_spawn() {
    for version in ["1.0-SNAPSHOT", "LATEST", "RELEASE", "[1,2)", "../anything"] {
        assert!(Coordinate::new("demo", "root", version, "").is_err(), "{version}");
    }
    assert!(Coordinate::new("demo..oops", "root", "1", "").is_err());
    assert!(Coordinate::new("demo", "root", "1", "bad/name").is_err());
    let f = Fixture::new();
    let root = f.define(
        "self",
        "1",
        "<parent><groupId>demo</groupId><artifactId>self</artifactId><version>1</version></parent>",
    );
    let ctxt = f.context(&[]);
    assert!(f.resolve(&ctxt).graph(root, None, BTreeSet::new()).unwrap_err().contains("cyclic"));
}

#[test]
fn encoded_local_repository_url_preserves_identity_and_refuses_authority() {
    let f = Fixture::new();
    let mirror = f.0.join("mirror space #1% vég");
    fs::create_dir(&mirror).unwrap();
    let url = crate::foreign::file_path_url(&mirror.canonicalize().unwrap()).unwrap();
    let repository = Repository::parse(&url, &f.0).unwrap();
    assert!(url.contains("mirror%20space%20%231%25%20v%C3%A9g"));
    let file = "example/jvm/1.0/example-1.0.pom";
    assert_eq!(repository.source(file), format!("{url}/{file}"));
    atomic_write(&mirror.join(file), b"<project/>").unwrap();
    assert!(repository.read(file, 64, true).unwrap().is_some());
    assert!(Repository::parse("file://server/mirror", &f.0).is_err());
    assert!(Repository::parse("file:///bad/%2e%2e/path", &f.0).is_err());
}
