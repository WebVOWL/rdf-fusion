//! A minimal XML element tree, which the GML and KML parsers are built on.

use quick_xml::NsReader;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;

/// The maximum nesting depth of elements. Deeper documents are rejected, which bounds the
/// recursion when the element tree is traversed (and dropped).
const MAX_DEPTH: usize = 64;

/// An XML element with its attributes, text, and child elements.
pub(super) struct Element {
    /// The local name of the element.
    pub(super) name: String,
    /// The namespace of the element, or `None` if it has none or its prefix is not declared.
    pub(super) namespace: Option<String>,
    /// The attributes, without the namespace declarations.
    pub(super) attributes: Vec<Attribute>,
    /// The character data, with references resolved. Comments do not separate it.
    pub(super) text: String,
    pub(super) children: Vec<Element>,
}

/// An attribute of an [`Element`].
pub(super) struct Attribute {
    /// The namespace of the attribute. Unprefixed attributes have none, like attributes whose
    /// prefix is not declared.
    pub(super) namespace: Option<String>,
    /// Whether the name has a prefix, which may not be declared.
    pub(super) is_prefixed: bool,
    /// The local name of the attribute.
    pub(super) name: String,
    pub(super) value: String,
}

impl Element {
    /// Parses a document with a single root element. Returns `None` for documents that are not
    /// well-formed or nested deeper than [`MAX_DEPTH`].
    pub(super) fn parse(input: &str) -> Option<Element> {
        // The text is not trimmed, as trimming each piece would join the values around a comment.
        let mut reader = NsReader::from_str(input);

        let mut stack: Vec<Element> = Vec::new();
        let mut root = None;
        loop {
            let (namespace, event) = reader.read_resolved_event().ok()?;
            let namespace = owned_namespace(namespace);
            let element = match event {
                Event::Start(start) => {
                    if stack.len() >= MAX_DEPTH {
                        return None;
                    }
                    stack.push(Element::from_start(&reader, &start, namespace)?);
                    continue;
                }
                Event::Empty(start) => Element::from_start(&reader, &start, namespace)?,
                Event::End(_) => stack.pop()?,
                Event::Text(text) => {
                    // Character references and the predefined entities are resolved. Entities
                    // declared in a DTD are not supported.
                    let text = text.unescape().ok()?;
                    match stack.last_mut() {
                        Some(parent) => parent.text.push_str(&text),
                        // Only whitespace may surround the root element.
                        None if text.trim().is_empty() => {}
                        None => return None,
                    }
                    continue;
                }
                Event::CData(data) => {
                    stack.last_mut()?.text.push_str(&data.decode().ok()?);
                    continue;
                }
                Event::Eof => break,
                _ => continue,
            };

            match stack.last_mut() {
                Some(parent) => parent.children.push(element),
                None if root.is_none() => root = Some(element),
                None => return None,
            }
        }

        if !stack.is_empty() {
            return None;
        }
        root
    }

    fn from_start(
        reader: &NsReader<&[u8]>,
        start: &BytesStart<'_>,
        namespace: Option<String>,
    ) -> Option<Element> {
        let name = std::str::from_utf8(start.local_name().as_ref())
            .ok()?
            .to_owned();
        let mut attributes = Vec::new();
        for attribute in start.attributes() {
            let attribute = attribute.ok()?;
            if attribute.key.as_namespace_binding().is_some() {
                continue;
            }
            let (namespace, local_name) = reader.resolve_attribute(attribute.key);
            attributes.push(Attribute {
                namespace: owned_namespace(namespace),
                is_prefixed: attribute.key.prefix().is_some(),
                name: std::str::from_utf8(local_name.as_ref()).ok()?.to_owned(),
                value: attribute
                    .decode_and_unescape_value(reader.decoder())
                    .ok()?
                    .into_owned(),
            });
        }

        Some(Element {
            name,
            namespace,
            attributes,
            text: String::new(),
            children: Vec::new(),
        })
    }

    /// Returns the value of the unprefixed attribute with the given name.
    pub(super) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| !attribute.is_prefixed && attribute.name == name)
            .map(|attribute| attribute.value.as_str())
    }

    /// Returns the value of the attribute with the given namespace and local name.
    pub(super) fn namespaced_attribute(
        &self,
        namespace: &str,
        name: &str,
    ) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| {
                attribute.namespace.as_deref() == Some(namespace)
                    && attribute.name == name
            })
            .map(|attribute| attribute.value.as_str())
    }

    /// Returns the child elements, or `None` if the element also contains text.
    pub(super) fn element_content(&self) -> Option<&[Element]> {
        self.text
            .trim()
            .is_empty()
            .then_some(self.children.as_slice())
    }

    /// Returns the text, or `None` if the element also contains child elements.
    pub(super) fn text_content(&self) -> Option<&str> {
        self.children.is_empty().then_some(self.text.as_str())
    }
}

/// Returns the namespace of a resolved name. Undeclared prefixes resolve to no namespace, as the
/// geometry parsers match names by their local part.
fn owned_namespace(namespace: ResolveResult<'_>) -> Option<String> {
    match namespace {
        ResolveResult::Bound(namespace) => {
            String::from_utf8(namespace.as_ref().to_vec()).ok()
        }
        ResolveResult::Unbound | ResolveResult::Unknown(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_namespaces() {
        let root = Element::parse(
            r#"<g:Point xmlns:g="http://www.opengis.net/gml/3.2" g:id="p" srsName="crs"><pos xmlns="urn:x">1 2</pos></g:Point>"#,
        )
        .unwrap();
        assert_eq!(root.name, "Point");
        assert_eq!(
            root.namespace.as_deref(),
            Some("http://www.opengis.net/gml/3.2")
        );
        assert_eq!(root.attribute("srsName"), Some("crs"));
        assert_eq!(root.attribute("id"), None);
        assert_eq!(
            root.namespaced_attribute("http://www.opengis.net/gml/3.2", "id"),
            Some("p")
        );
        // Namespace declarations are not attributes.
        assert_eq!(root.attributes.len(), 2);
        assert_eq!(root.children[0].namespace.as_deref(), Some("urn:x"));
    }

    #[test]
    fn rejects_malformed_documents() {
        assert!(Element::parse("<Point><coordinates>1,2</coordinates>").is_none());
        assert!(Element::parse("<a/><b/>").is_none());
        assert!(Element::parse("<a>").is_none());
        assert!(Element::parse("text").is_none());
        let nested = format!("{}{}", "<a>".repeat(100), "</a>".repeat(100));
        assert!(Element::parse(&nested).is_none());
        // Undeclared prefixes are accepted without a namespace.
        let root = Element::parse("<gml:Point/>").unwrap();
        assert_eq!((root.name.as_str(), root.namespace), ("Point", None));
    }

    #[test]
    fn distinguishes_undeclared_prefixes_from_unprefixed_attributes() {
        let root =
            Element::parse(r#"<Point x:srsDimension="3" gml:id="p" srsName="crs"/>"#)
                .unwrap();
        assert_eq!(root.attribute("srsDimension"), None);
        assert_eq!(root.attribute("id"), None);
        assert_eq!(root.attribute("srsName"), Some("crs"));
        let attribute = &root.attributes[0];
        assert!(attribute.is_prefixed && attribute.namespace.is_none());
    }
}
