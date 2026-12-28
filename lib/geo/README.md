# GeoSPARQL extension for RDF Fusion

This crate extends RDF Fusion with GeoSPARQL.

It currently implements 73% of the GeoSPARQL specification.

## Performance benchmark

### Dataset

Use the _Scalability-500M_ reference dataset from the [Geographica 2](https://doi.org/10.1007/s13740-021-00118-x) benchmark.
It combines OpenStreeMap (OSM) and CORINE Land Cover (CLC2012) datasets with highly complex geometries covering many European countries (Wales, Scotland, Greece, Northern Ireland, England, and Germany). CLC-2012 is the 2012 version of the CLC dataset and its data covers the 33 European Environment Agency member countries and six cooperating countries.
The combined dataset totals $\approx$ 484 million triples and takes up $\approx$ 100 GB of storage.

Data source: https://geographica2.di.uoa.gr/#refGeographica

Another dataset is the Yago2Geo dataset: https://yago2geo.di.uoa.gr/data/yago2geo_osm.zip (2.1 GB)
We're using this instead, as Jena uses 42 GB RAM just to store this tiny dataset
(at this memory rate, Jena would require 2.2 TB RAM to load _Scalability-500M_)

### Benchmarked systems

- [Jena GeoSPARQL Fuseki](https://jena.apache.org/documentation/geosparql/geosparql-fuseki.html)
    - DL: https://repo1.maven.org/maven2/org/apache/jena/jena-fuseki-geosparql/6.3.0/
- [RDF Fusion](https://codeberg.org/tschwarzinger/rdf-fusion)

### Related benchmark work

There's a recent paper (3 months old) by the authors of Geographica which makes a benchmark framework for GeoSPARQL benchmarking named _GeoRDFBench_.
Source: https://doi.org/10.4230/TGDK.4.2.8
Git: https://github.com/tioannid/geordfbench

Then of course the GeoSPARL 1.0 compliance benchmark we're using.

And Geographica 1 and 2 (incremental improvements by same authors)

Also compliance benchmark involving DGGS and GeoSPARQL (https://ceur-ws.org/Vol-3157/paper7.pdf) by the same authors as our compliance benchmark.

- https://yago2geo.di.uoa.gr

- LinkedGeoData: https://journals.sagepub.com/doi/pdf/10.3233/SW-2011-0052

### Running the benchmark

First you must start the server you wish to benchmark:

- RDF Fusion CLI

    ```bash
    # Build CLI
    cargo build -p rdf-fusion-cli --release
    ```

    ```bash
    # Load data
    ./target/release/rdf-fusion --storage-type delta-quads --location file://tmp/geo_bench_db load OSM_extended.nt

    # Serve
    ./target/release/rdf-fusion --storage-type delta-quads --location file://tmp/geo_bench_db serve
    ```

- Apache Jena Fuseki GeoSPARQL
    ```bash
    java -Xmx80G -jar jena-fuseki-geosparql-6.3.0.jar -rf "OSM_extended.nt"
    ```

To build the benchmarking tool:

```bash
cargo build -p rdf-fusion-geo --bin rdf-fusion-geo --all-features --profile profiling-nonlto
```

To run it:

```bash
./target/profiling-nonlto/rdf-fusion-geo --help
```
