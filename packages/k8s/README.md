# k8s

Typed local Kubernetes manifest generation and schema validation in pure Carrot (issue #1835).

## Scope

- Strictly local manifest artifact generation and validation — no cluster authentication, no kubeconfig reading, no `kubectl apply`, and no network calls.
- Backed by a pinned upstream-derived Kubernetes **v1.31** schema subset (`fixtures/k8s_v1_31_schema.json`) covering:
  - `apps/v1` `Deployment`
  - `v1` `Service` (`ClusterIP`, `NodePort`, `LoadBalancer`)
  - `v1` `ConfigMap`
- Deterministic YAML and JSON emission (sorted map keys for `labels`, `annotations`, `matchLabels`, `selector`, `data`, `requests`, and `limits`, plus `---`-separated multi-document `ManifestBundle` YAML).
- Local schema and semantic validation (`Deployment.validate()`, `Service.validate()`, `ConfigMap.validate()`, `validate_manifest_json`, `validate_manifest_yaml`) catching RFC 1123 name violations, invalid ports, negative replicas, selector/template label mismatches, and unsupported/unknown fields with exact field paths and allowed-field hints.

## Example

```carrot
use k8s.{
    ConfigMap,
    Container,
    ContainerPort,
    Deployment,
    DeploymentSpec,
    LabelSelector,
    ManifestBundle,
    ObjectMeta,
    PodSpec,
    PodTemplateSpec,
    Service,
    ServicePort,
    ServiceSpec,
    ServiceType,
    validate_manifest_yaml,
}

fn main(): Result<()> {
    let app = Container.new("web", "ghcr.io/example/web:1.0").with_port(ContainerPort.new(8080))
    let tpl = PodTemplateSpec.new(
        ObjectMeta.new("web").with_label("app", "web"),
        PodSpec.new().with_container(app),
    )
    let dep = Deployment.new(
        "web",
        DeploymentSpec.new(LabelSelector.new().with_match_label("app", "web"), tpl).with_replicas(2),
    ).with_namespace("default")

    let svc = Service.new(
        "web",
        ServiceSpec.new()
            .with_type(ServiceType.ClusterIP)
            .with_selector("app", "web")
            .with_port(ServicePort.new(80).with_target_port(8080)),
    ).with_namespace("default")

    let cm = ConfigMap.new("web-config").with_namespace("default").with_entry("LOG_LEVEL", "info")

    let mut bundle = ManifestBundle.new()
    bundle.add_deployment(dep)
    bundle.add_service(svc)
    bundle.add_config_map(cm)

    let yaml_text = bundle.to_yaml()?
    let report = validate_manifest_yaml(yaml_text.as_str())?
    assert(report.is_valid())?
    println("{yaml_text}")
    Result.Ok(())
}
```
