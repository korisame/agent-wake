# Project only public fields. Replacing a home directory string in arbitrary
# metadata would retain file URLs, author e-mails and absolute Cargo paths.
def require($ok; $message): if $ok then . else error($message) end;
def package_field: type == "string" and test("^[A-Za-z0-9._+-]+$");
def lib:
  require(.type == "library" and (.name|package_field) and (.version|package_field)
    and .purl == "pkg:cargo/\(.name)@\(.version)"
    and (.scope == "required" or .scope == "excluded")
    and .hashes == [{alg:"SHA-256", content:.hashes[0].content}]
    and (.hashes[0].content|test("^[a-f0-9]{64}$"))
    and (.licenses|length) > 0
    and all(.licenses[]; .expression|test("^[A-Za-z0-9().+ -]+$"));
    "unrecognized dependency metadata")
  | {type, name, version, scope, purl, "bom-ref": .purl,
     licenses: [.licenses[] | {expression}], hashes};

$metadata[0] as $cargo
| .metadata.component as $local
| require(.bomFormat == "CycloneDX" and .specVersion == "1.7"
    and .metadata.tools == [{vendor:"CycloneDX",name:"cargo-cyclonedx",version:"0.5.10"}]
    and $local.name == "agent-wake" and ($local.version|package_field)
    and $local."bom-ref" == $cargo.resolve.root
    and $cargo.workspace_members == [$cargo.resolve.root]
    and any($cargo.packages[]; .id == $cargo.resolve.root and .license_file == "../LICENSE")
    and all($cargo.packages[]; .id == $cargo.resolve.root
        or .source == "registry+https://github.com/rust-lang/crates.io-index");
    "check generator version, project and sources")
| "agent-wake@\($local.version)" as $root
| (.components | map(lib) | sort_by(.purl)) as $libraries
| require(([$libraries[]|[.name, .version, .hashes[0].content]]|sort) ==
    ($checksums|split("\n")|map(select(length>0)|split("\t"))|sort);
    "Cargo.lock checksums or packages differ")
| require(([.components[]."bom-ref"]|unique|length) == ($libraries|length)
    and ([$libraries[].purl]|unique|length) == ($libraries|length)
    and ([.components[]|[."bom-ref",.name,.version]] + [[$local."bom-ref",$local.name,$local.version]]|sort)
      == ([$cargo.packages[]|[.id,.name,.version]]|sort)
    and ([.dependencies[]|[.ref,((.dependsOn//[])|sort)]]|sort)
      == ([$cargo.resolve.nodes[]|[.id,(.dependencies|sort)]]|sort);
    "Cargo metadata or dependency graph differs")
| (INDEX(.components[]; ."bom-ref") | map_values(.purl) | .[$cargo.resolve.root]=$root) as $refs
| {bomFormat, specVersion, version: 1,
   metadata: {
     tools: {components: [{type:"application",name:"cargo-cyclonedx",version:"0.5.10"}]},
     properties:[{name:"cdx:rustc:sbom:target:all_targets",value:"true"}],
     component: {type:"application", name:"agent-wake", version:$local.version, "bom-ref":$root,
       licenses:[{license:{name:"Agent Wake License 1.0",
         url:"https://github.com/korisame/agent-wake/blob/v\($local.version)/LICENSE"}}]}
   },
   components: $libraries,
   dependencies: ([.dependencies[] |
     {ref: ($refs[.ref] // error("unknown package")),
      dependsOn: ([(.dependsOn // [])[] | $refs[.] // error("unknown edge")]|sort)}
   ]|sort_by(.ref))}
