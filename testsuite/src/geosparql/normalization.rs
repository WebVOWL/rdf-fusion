//! Normalization of geometry literals in query results.
//!
//! The same geometry can be serialized in different ways (e.g., `POLYGON ((1 2, 3 4))` and
//! `Polygon((1 2,3 4))`). As described in the paper, geometry literals are normalized before the
//! actual and the expected results are compared.

use crate::vocab::geo;
use crate::w3c::utils::StaticQueryResults;
use quick_xml::NsReader;
use quick_xml::escape::escape;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use rdf_fusion::common::{Literal, Term};

/// Normalizes the WKT and GML literals in the given solutions.
pub fn normalize_geometry_literals(results: StaticQueryResults) -> StaticQueryResults {
    match results {
        StaticQueryResults::Solutions {
            variables,
            solutions,
            ordered,
        } => StaticQueryResults::Solutions {
            variables,
            solutions: solutions
                .into_iter()
                .map(|solution| {
                    solution
                        .into_iter()
                        .map(|(variable, value)| (variable, normalize_term(value)))
                        .collect()
                })
                .collect(),
            ordered,
        },
        // The benchmark only contains SELECT queries
        results => results,
    }
}

fn normalize_term(term: Term) -> Term {
    let Term::Literal(literal) = term else {
        return term;
    };

    let normalized = if literal.datatype() == geo::WKT_LITERAL {
        normalize_wkt(literal.value())
    } else if literal.datatype() == geo::GML_LITERAL {
        normalize_gml(literal.value())
    } else {
        return literal.into();
    };
    Literal::new_typed_literal(normalized, literal.datatype()).into()
}

/// Lower-cases a WKT literal and removes all whitespace that does not separate two tokens
/// (e.g., the coordinates of a point).
fn normalize_wkt(wkt: &str) -> String {
    let mut normalized = String::with_capacity(wkt.len());
    let mut after_whitespace = false;
    for c in wkt.trim().chars() {
        if c.is_whitespace() {
            after_whitespace = true;
            continue;
        }
        if after_whitespace
            && !is_wkt_delimiter(c)
            && !normalized.ends_with(is_wkt_delimiter)
        {
            normalized.push(' ');
        }
        after_whitespace = false;
        normalized.extend(c.to_lowercase());
    }
    normalized
}

fn is_wkt_delimiter(c: char) -> bool {
    matches!(c, '(' | ')' | ',' | '<' | '>')
}

/// Canonicalizes a GML literal. Falls back to the trimmed literal if it is not well-formed XML.
fn normalize_gml(gml: &str) -> String {
    canonicalize_xml(gml).unwrap_or_else(|| gml.trim().to_owned())
}

/// Serializes the XML document such that namespace prefixes, the order of attributes, empty
/// element tags, comments, and insignificant whitespace do not matter. Element and attribute names
/// are written in Clark notation (`{namespace}local-name`).
fn canonicalize_xml(xml: &str) -> Option<String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;

    let mut canonical = String::with_capacity(xml.len());
    // Comments and CDATA sections split text into several events. The whitespace is collapsed
    // once the text is complete, so that a space next to a comment still separates two tokens.
    let mut text = String::new();
    loop {
        let (namespace, event) = reader.read_resolved_event().ok()?;
        if matches!(event, Event::Start(_) | Event::End(_) | Event::Eof) {
            canonical.push_str(&escape(collapse_whitespace(&text)));
            text.clear();
        }
        match event {
            Event::Start(start) => {
                canonical.push('<');
                canonical
                    .push_str(&expanded_name(namespace, start.local_name().as_ref())?);

                let mut attributes = Vec::new();
                for attribute in start.attributes() {
                    let attribute = attribute.ok()?;
                    if attribute.key.as_namespace_binding().is_some() {
                        // Namespace declarations are already reflected in the expanded names
                        continue;
                    }
                    let (namespace, local_name) = reader.resolve_attribute(attribute.key);
                    attributes.push((
                        expanded_name(namespace, local_name.as_ref())?,
                        collapse_whitespace(&attribute.unescape_value().ok()?),
                    ));
                }
                attributes.sort();
                for (name, value) in attributes {
                    canonical.push_str(&format!(" {name}=\"{}\"", escape(value)));
                }
                canonical.push('>');
            }
            Event::End(end) => {
                canonical.push_str("</");
                canonical.push_str(&expanded_name(namespace, end.local_name().as_ref())?);
                canonical.push('>');
            }
            Event::Text(part) => text.push_str(&part.unescape().ok()?),
            Event::CData(part) => text.push_str(&part.decode().ok()?),
            Event::Eof => return Some(canonical),
            // Comments, processing instructions, and declarations do not describe the geometry
            _ => {}
        }
    }
}

fn expanded_name(namespace: ResolveResult<'_>, local_name: &[u8]) -> Option<String> {
    let local_name = std::str::from_utf8(local_name).ok()?;
    match namespace {
        ResolveResult::Bound(namespace) => Some(format!(
            "{{{}}}{local_name}",
            std::str::from_utf8(namespace.as_ref()).ok()?
        )),
        ResolveResult::Unbound => Some(local_name.to_owned()),
        ResolveResult::Unknown(_) => None,
    }
}

fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wkt_ignores_case_and_insignificant_whitespace() {
        let normalized = normalize_wkt(
            "\n  <http://www.opengis.net/def/crs/OGC/1.3/CRS84> Polygon((-83.6 34.1, -83.2 34.1))\n",
        );
        assert_eq!(
            normalized,
            "<http://www.opengis.net/def/crs/ogc/1.3/crs84>polygon((-83.6 34.1,-83.2 34.1))"
        );
        assert_eq!(
            normalize_wkt(
                "<http://www.opengis.net/def/crs/OGC/1.3/CRS84>POLYGON ( (-83.6  34.1,-83.2 34.1) )"
            ),
            normalized
        );
    }

    #[test]
    fn wkt_keeps_whitespace_between_tokens() {
        assert_eq!(normalize_wkt("Point(1 23)"), "point(1 23)");
        assert_ne!(normalize_wkt("Point(1 23)"), normalize_wkt("Point(12 3)"));
        assert_eq!(normalize_wkt("LineString  EMPTY"), "linestring empty");
        assert_eq!(normalize_wkt("  "), "");
    }

    #[test]
    fn gml_ignores_prefixes_attribute_order_and_whitespace() {
        let compact = normalize_gml(
            r#"<gml:Point xmlns:gml="http://www.opengis.net/ont/gml" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:pos>-83.4 34.3</gml:pos></gml:Point>"#,
        );
        assert_eq!(
            compact,
            r#"<{http://www.opengis.net/ont/gml}Point srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><{http://www.opengis.net/ont/gml}pos>-83.4 34.3</{http://www.opengis.net/ont/gml}pos></{http://www.opengis.net/ont/gml}Point>"#
        );
        assert_eq!(
            normalize_gml(
                r#"
                <!-- Point A -->
                <Point srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84" xmlns="http://www.opengis.net/ont/gml">
                    <pos> -83.4  34.3 </pos>
                </Point>
                "#
            ),
            compact
        );
        assert_ne!(
            normalize_gml(
                r#"<gml:Point xmlns:gml="http://www.opengis.net/ont/gml" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:pos>-83.4 34.4</gml:pos></gml:Point>"#
            ),
            compact
        );
    }

    #[test]
    fn gml_keeps_whitespace_next_to_comments_and_cdata_sections() {
        let expected = normalize_gml("<posList>1 2 3 4</posList>");
        assert_eq!(
            normalize_gml("<posList>1 2 <!-- c --> 3 4</posList>"),
            expected
        );
        assert_eq!(
            normalize_gml("<posList>1 2 <![CDATA[3 4]]></posList>"),
            expected
        );
        assert_eq!(
            normalize_gml("<posList>1 2<![CDATA[ 3]]> 4</posList>"),
            expected
        );
        assert_ne!(
            normalize_gml("<posList>1 2 <!-- c --> 3 4</posList>"),
            normalize_gml("<posList>1 23 4</posList>")
        );
    }

    #[test]
    fn gml_expands_empty_elements() {
        assert_eq!(
            normalize_gml("<Point><pos/></Point>"),
            normalize_gml("<Point><pos></pos></Point>")
        );
    }

    #[test]
    fn gml_falls_back_to_trimmed_literal_if_not_well_formed() {
        assert_eq!(normalize_gml(" <a><b></a> "), "<a><b></a>");
        assert_eq!(normalize_gml(" <x:a/> "), "<x:a/>");
    }
}
