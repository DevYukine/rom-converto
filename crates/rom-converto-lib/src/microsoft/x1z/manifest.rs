//! Package manifests of Xbox One and Series X|S titles: `AppxManifest.xml`
//! (root `Package`) and `MicrosoftGame.Config` (root `Game`).

use std::borrow::Cow;
use std::collections::HashSet;

use encoding_rs::{Encoding, UTF_8};
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use super::error::{X1zError, X1zResult};

/// Real manifests nest fewer than ten levels.
const MAX_DEPTH: usize = 128;

/// The fields of a package manifest that packing and inspection use.
#[derive(Debug, Clone)]
pub(crate) struct Manifest {
    pub identity_name: String,
    pub publisher: String,
    pub version: [u16; 4],
    /// As the manifest spells it, empty when it names none.
    pub arch: String,
    pub resource_id: String,
    /// Can be an `ms-resource:` reference, see [`is_resource_reference`].
    pub display_name: String,
    /// Relative to the package root, as the manifest spells it.
    pub executable: String,
    pub is_content_package: bool,
    /// Whether this is a `MicrosoftGame.Config`.
    pub is_gdk: bool,
    /// In RFC 4122 byte order.
    pub scid: Option<[u8; 16]>,
    pub title_id: Option<u32>,
    /// In RFC 4122 byte order, without duplicates.
    pub allowed_products: Vec<[u8; 16]>,
    /// Relative to the package root, as the manifest spells it.
    pub logo: Option<String>,
    pub families: DeviceFamilies,
}

/// The device families a `MicrosoftGame.Config` targets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DeviceFamilies {
    pub xbox_one: bool,
    pub scarlett: bool,
    pub pc: bool,
}

impl DeviceFamilies {
    fn add(&mut self, name: &str) {
        match name.to_ascii_lowercase().as_str() {
            "xboxone" => self.xbox_one = true,
            "scarlett" => self.scarlett = true,
            "pc" => self.pc = true,
            _ => {}
        }
    }
}

struct Element {
    /// The local name in lower case.
    name: String,
    /// The text directly inside the element, without that of its children.
    text: String,
}

/// Parses an `AppxManifest.xml` or a `MicrosoftGame.Config`, in UTF-8 or in
/// UTF-16 with a byte order mark.
///
/// # Errors
/// Fails on malformed XML, an entity XML does not predefine, a root element
/// of another name, a missing identity, and a malformed version or allowed
/// product id.
pub(crate) fn parse(data: &[u8]) -> X1zResult<Manifest> {
    let xml = decode(data)?;
    let mut reader = Reader::from_str(&xml);
    reader.config_mut().expand_empty_elements = true;

    let mut fields = Fields::default();
    let mut is_gdk = None;
    let mut stack: Vec<Element> = Vec::new();
    loop {
        match reader.read_event().map_err(malformed)? {
            Event::Start(tag) => {
                let name = tag.local_name().into_inner().to_ascii_lowercase();
                if stack.is_empty() {
                    if is_gdk.is_some() {
                        return Err(invalid("it has more than one root element"));
                    }
                    is_gdk = Some(match name.as_str() {
                        "package" => false,
                        "game" => true,
                        _ => return Err(invalid("its root element is neither Package nor Game")),
                    });
                }
                if stack.len() == MAX_DEPTH {
                    return Err(invalid("its elements are nested too deeply"));
                }
                fields.read_attributes(parent_name(&stack), &name, &tag)?;
                stack.push(Element {
                    name,
                    text: String::new(),
                });
            }
            Event::End(_) => {
                if let Some(element) = stack.pop() {
                    fields.read_text(parent_name(&stack), &element.name, element.text.trim());
                }
            }
            Event::Text(text) => push_text(&mut stack, &text.xml10_content())?,
            Event::CData(text) => push_text(&mut stack, &text.xml10_content())?,
            Event::GeneralRef(reference) => {
                match reference.resolve_char_ref().map_err(malformed)? {
                    Some(ch) => push_text(&mut stack, ch.encode_utf8(&mut [0; 4]))?,
                    None => {
                        let text = resolve_xml_entity(&reference)
                            .ok_or_else(|| invalid("it uses an unknown entity"))?;
                        push_text(&mut stack, text)?;
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(invalid("it ends inside an element"));
    }
    let is_gdk = is_gdk.ok_or_else(|| invalid("it has no root element"))?;
    fields.finish(is_gdk)
}

/// Whether a display name is a reference into the package's resource index
/// instead of text to show.
pub(crate) fn is_resource_reference(name: &str) -> bool {
    name.split_once(':').is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("ms-resource") || scheme.eq_ignore_ascii_case("ms-resources")
    })
}

/// Parses up to four dotted numbers, with 0 for each missing part.
pub(crate) fn parse_version(text: &str) -> Option<[u16; 4]> {
    let mut version = [0u16; 4];
    for (index, part) in text.split('.').enumerate() {
        // `parse` alone accepts a leading `+`.
        if !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *version.get_mut(index)? = part.parse().ok()?;
    }
    Some(version)
}

/// The manifest values as found, before the precedence between their
/// sources is settled.
#[derive(Default)]
struct Fields {
    identity_name: Option<String>,
    publisher: Option<String>,
    version: Option<String>,
    arch: Option<String>,
    arch_element: Option<String>,
    resource_id: Option<String>,
    display_name: Option<String>,
    executable: Option<String>,
    logo: Option<String>,
    is_content_package: bool,
    scid: Option<[u8; 16]>,
    primary_scid: Option<[u8; 16]>,
    scid_element: Option<[u8; 16]>,
    title_id: Option<u32>,
    title_id_element: Option<u32>,
    allowed_products: Vec<[u8; 16]>,
    seen_products: HashSet<[u8; 16]>,
    families: DeviceFamilies,
}

impl Fields {
    fn read_attributes(
        &mut self,
        parent: &str,
        element: &str,
        tag: &BytesStart<'_>,
    ) -> X1zResult<()> {
        for attribute in tag.attributes() {
            let attribute = attribute.map_err(|err| malformed(err.into()))?;
            let value = attribute
                .normalized_value_with(XmlVersion::Implicit1_0, 1, resolve_xml_entity)
                .map_err(malformed)?;
            // The local name of `xmlns:Name` would pass for an attribute.
            if attribute.key.as_namespace_binding().is_some() {
                continue;
            }
            let name = attribute.key.local_name().into_inner().to_ascii_lowercase();
            self.read_attribute(parent, element, &name, &value)?;
        }
        Ok(())
    }

    fn read_attribute(
        &mut self,
        parent: &str,
        element: &str,
        name: &str,
        value: &str,
    ) -> X1zResult<()> {
        match (parent, element, name) {
            ("package" | "game", "identity", "name") => set_first(&mut self.identity_name, value),
            ("package" | "game", "identity", "publisher") => set_first(&mut self.publisher, value),
            ("package" | "game", "identity", "version") => set_first(&mut self.version, value),
            ("package" | "game", "identity", "processorarchitecture") => {
                set_first(&mut self.arch, value);
            }
            ("package" | "game", "identity", "resourceid") => {
                set_first(&mut self.resource_id, value);
            }
            ("applications", "application", "executable")
            | ("executablelist", "executable", "name") => set_first(&mut self.executable, value),
            ("executablelist", "executable", "targetdevicefamily") => self.families.add(value),
            (_, "shellvisuals", "defaultdisplayname") => {
                set_first(&mut self.display_name, value.trim());
            }
            (_, "shellvisuals", "storelogo") => set_first(&mut self.logo, value),
            (_, "xboxlive", "serviceconfigid") => self.scid = self.scid.or(parse_guid(value)),
            (_, "xboxlive", "primaryserviceconfigid") => {
                self.primary_scid = self.primary_scid.or(parse_guid(value));
            }
            (_, "xboxlive", "titleid") => self.title_id = self.title_id.or(parse_title_id(value)),
            (_, "allowedproduct", "id") => {
                let id = parse_guid(value)
                    .ok_or_else(|| invalid("an AllowedProduct id is not a GUID"))?;
                if self.seen_products.insert(id) {
                    self.allowed_products.push(id);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn read_text(&mut self, parent: &str, element: &str, text: &str) {
        match (parent, element) {
            ("properties", "displayname") => set_first(&mut self.display_name, text),
            ("properties", "logo") => set_first(&mut self.logo, text),
            (_, "contentpackage") => {
                self.is_content_package |= text.eq_ignore_ascii_case("true");
            }
            (_, "targetdevicefamilyfordlc") if !text.is_empty() => {
                self.is_content_package = true;
                self.families.add(text);
            }
            (_, "processorarchitecture") => set_first(&mut self.arch_element, text),
            (_, "serviceconfigid") => self.scid_element = self.scid_element.or(parse_guid(text)),
            (_, "titleid") => {
                self.title_id_element = self.title_id_element.or(parse_title_id(text));
            }
            _ => {}
        }
    }

    fn finish(self, is_gdk: bool) -> X1zResult<Manifest> {
        let identity_name = self
            .identity_name
            .filter(|name| !name.is_empty())
            .ok_or_else(|| invalid("it has no Identity with a Name"))?;
        let version = match &self.version {
            Some(text) => parse_version(text)
                .ok_or_else(|| invalid("its Identity Version is not four numbers"))?,
            None => [0; 4],
        };
        Ok(Manifest {
            identity_name,
            publisher: self.publisher.unwrap_or_default(),
            version,
            arch: self.arch.or(self.arch_element).unwrap_or_default(),
            resource_id: self.resource_id.unwrap_or_default(),
            display_name: self.display_name.unwrap_or_default(),
            executable: self.executable.unwrap_or_default(),
            is_content_package: self.is_content_package,
            is_gdk,
            // A container header stores an absent id as zeros.
            scid: self
                .scid
                .or(self.primary_scid)
                .or(self.scid_element)
                .filter(|scid| *scid != [0; 16]),
            title_id: self.title_id.or(self.title_id_element),
            allowed_products: self.allowed_products,
            logo: self.logo.filter(|logo| !logo.is_empty()),
            families: self.families,
        })
    }
}

fn decode(data: &[u8]) -> X1zResult<Cow<'_, str>> {
    let (encoding, bom_len) = Encoding::for_bom(data).unwrap_or((UTF_8, 0));
    encoding
        .decode_without_bom_handling_and_without_replacement(&data[bom_len..])
        // XML has no NUL, but UTF-16 without a byte order mark is full of them.
        .filter(|xml| !xml.contains('\0'))
        .ok_or_else(|| invalid("its text is neither UTF-8 nor UTF-16 with a byte order mark"))
}

fn parent_name(stack: &[Element]) -> &str {
    stack.last().map_or("", |element| &element.name)
}

fn push_text(stack: &mut [Element], text: &str) -> X1zResult<()> {
    match stack.last_mut() {
        Some(element) => element.text.push_str(text),
        None if text.trim().is_empty() => {}
        None => return Err(invalid("it has text outside its root element")),
    }
    Ok(())
}

fn set_first(slot: &mut Option<String>, value: &str) {
    if slot.is_none() {
        *slot = Some(value.to_string());
    }
}

fn parse_guid(text: &str) -> Option<[u8; 16]> {
    let groups: Vec<&str> = text.trim().split('-').collect();
    if !groups
        .iter()
        .map(|group| group.len())
        .eq([8usize, 4, 4, 4, 12])
    {
        return None;
    }
    let mut guid = [0u8; 16];
    hex::decode_to_slice(groups.concat(), &mut guid).ok()?;
    Some(guid)
}

fn parse_title_id(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if digits.len() > 8 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

fn malformed(err: quick_xml::Error) -> X1zError {
    X1zError::Manifest(err.to_string())
}

fn invalid(reason: &str) -> X1zError {
    X1zError::Manifest(reason.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCID: [u8; 16] = [
        0x0C, 0x0A, 0x1B, 0x2C, 0x3D, 0x4E, 0x4F, 0x50, 0x8A, 0x6B, 0x7C, 0x8D, 0x9E, 0x0F, 0x1A,
        0x2B,
    ];

    const ERA_BASE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- comment -->
<Package xmlns="http://schemas.microsoft.com/appx/2010/manifest" xmlns:mx="http://schemas.microsoft.com/appx/2013/xbox/manifest" IgnorableNamespaces="mx">
  <Identity Name="ContosoRacer" Publisher="CN=Publisher" Version="1.2.3.40" ProcessorArchitecture="x64" ResourceId="eu" />
  <Properties>
    <DisplayName>Contoso Racer &amp; Fr&#105;ends</DisplayName>
    <PublisherDisplayName>Contoso</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
  </Properties>
  <Applications>
    <Application Id="App" Executable="Bin\Racer.exe" EntryPoint="Racer.App">
      <VisualElements DisplayName="Tile name" />
      <Extensions>
        <mx:Extension Category="xbox.live">
          <mx:XboxLive TitleId="1A2B3C4D" PrimaryServiceConfigId="0c0a1b2c-3d4e-4f50-8a6b-7c8d9e0f1a2b" />
        </mx:Extension>
      </Extensions>
    </Application>
    <Application Id="Tool" Executable="Tool.exe" />
  </Applications>
</Package>
"#;

    const GDK_BASE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Game configVersion="1">
  <Identity Name="Contoso.Kart" Publisher="CN=Publisher" Version="2.0" />
  <TitleId>0x1a2b3c4d</TitleId>
  <ExecutableList>
    <Executable Name="Kart.exe" Id="Game" TargetDeviceFamily="XboxOne" />
    <Executable Name="KartS.exe" Id="GameS" TargetDeviceFamily="Scarlett" />
  </ExecutableList>
  <ShellVisuals DefaultDisplayName="Contoso Kart" StoreLogo="StoreLogo.png" />
</Game>
"#;

    fn package(body: &str) -> String {
        format!(
            r#"<Package><Identity Name="Contoso" Publisher="CN=Publisher" Version="1.0.0.0"/>{body}</Package>"#
        )
    }

    fn parse_package(body: &str) -> Manifest {
        parse(package(body).as_bytes()).unwrap()
    }

    fn utf16(text: &str, unit: fn(u16) -> [u8; 2]) -> Vec<u8> {
        let mut data = unit(0xFEFF).to_vec();
        data.extend(text.encode_utf16().flat_map(unit));
        data
    }

    #[test]
    fn an_era_base_manifest_gives_its_fields() {
        let manifest = parse(ERA_BASE.as_bytes()).unwrap();
        assert_eq!(manifest.identity_name, "ContosoRacer");
        assert_eq!(manifest.publisher, "CN=Publisher");
        assert_eq!(manifest.version, [1, 2, 3, 40]);
        assert_eq!(manifest.arch, "x64");
        assert_eq!(manifest.resource_id, "eu");
        assert_eq!(manifest.display_name, "Contoso Racer & Friends");
        assert_eq!(manifest.executable, r"Bin\Racer.exe");
        assert_eq!(manifest.logo.as_deref(), Some(r"Assets\StoreLogo.png"));
        assert_eq!(manifest.scid, Some(SCID));
        assert_eq!(manifest.title_id, Some(0x1A2B_3C4D));
        assert_eq!(manifest.families, DeviceFamilies::default());
        assert!(!manifest.is_content_package);
        assert!(!manifest.is_gdk);
        assert!(manifest.allowed_products.is_empty());
    }

    #[test]
    fn a_gdk_base_manifest_gives_its_fields_and_families() {
        let manifest = parse(GDK_BASE.as_bytes()).unwrap();
        assert!(manifest.is_gdk);
        assert!(!manifest.is_content_package);
        assert_eq!(manifest.version, [2, 0, 0, 0]);
        assert_eq!(manifest.display_name, "Contoso Kart");
        assert_eq!(manifest.executable, "Kart.exe");
        assert_eq!(manifest.logo.as_deref(), Some("StoreLogo.png"));
        assert_eq!(manifest.title_id, Some(0x1A2B_3C4D));
        assert_eq!(manifest.scid, None);
        assert_eq!(manifest.arch, "");
        let want = DeviceFamilies {
            xbox_one: true,
            scarlett: true,
            pc: false,
        };
        assert_eq!(manifest.families, want);
    }

    #[test]
    fn a_gdk_dlc_is_marked_by_its_target_family() {
        let config = |family: &str| {
            format!(
                r#"<Game><Identity Name="Pack" Publisher="CN=Publisher" Version="1.0.0.0"/>
                <ProcessorArchitecture>x64</ProcessorArchitecture>
                <TargetDeviceFamilyForDLC>{family}</TargetDeviceFamilyForDLC></Game>"#
            )
        };
        let dlc = parse(config("Scarlett").as_bytes()).unwrap();
        assert!(dlc.is_content_package);
        assert!(dlc.families.scarlett);
        assert!(!dlc.families.xbox_one);
        assert_eq!(dlc.arch, "x64");
        assert!(!parse(config(" ").as_bytes()).unwrap().is_content_package);
    }

    #[test]
    fn an_era_dlc_reads_nested_allowed_products_once() {
        let manifest = parse_package(
            r#"<Properties><mx:ContentPackage>true</mx:ContentPackage></Properties>
            <Extensions><mx:PackageExtension><mx:ContentPackage>
              <mx:AllowedProduct Id="6f9619ff-8b86-d011-b42d-00c04fc964ff"/>
              <mx:AllowedProduct Id="0C0A1B2C-3D4E-4F50-8A6B-7C8D9E0F1A2B"/>
              <mx:AllowedProduct Id="6F9619FF-8B86-D011-B42D-00C04FC964FF"/>
            </mx:ContentPackage></mx:PackageExtension></Extensions>"#,
        );
        assert!(manifest.is_content_package);
        let first = [
            0x6F, 0x96, 0x19, 0xFF, 0x8B, 0x86, 0xD0, 0x11, 0xB4, 0x2D, 0x00, 0xC0, 0x4F, 0xC9,
            0x64, 0xFF,
        ];
        assert_eq!(manifest.allowed_products, [first, SCID]);
    }

    #[test]
    fn a_content_package_element_that_only_wraps_products_marks_no_dlc() {
        let manifest = parse_package(
            r#"<mx:ContentPackage>
              <mx:AllowedProduct Id="6f9619ff-8b86-d011-b42d-00c04fc964ff"/>
            </mx:ContentPackage>"#,
        );
        assert!(!manifest.is_content_package);
        assert_eq!(manifest.allowed_products.len(), 1);
    }

    #[test]
    fn a_malformed_allowed_product_fails() {
        for id in ["", "6f9619ff", "6f9619ff-8b86-d011-b42d-00c04fc964fg"] {
            let xml = package(&format!(r#"<AllowedProduct Id="{id}"/>"#));
            assert!(parse(xml.as_bytes()).is_err(), "{id:?}");
        }
    }

    #[test]
    fn utf8_and_utf16_with_a_byte_order_mark_parse_the_same() {
        let xml = package("<Properties><DisplayName>Räcer 東京</DisplayName></Properties>");
        let bom_utf8 = [&b"\xEF\xBB\xBF"[..], xml.as_bytes()].concat();
        for data in [
            xml.clone().into_bytes(),
            bom_utf8,
            utf16(&xml, u16::to_le_bytes),
            utf16(&xml, u16::to_be_bytes),
        ] {
            assert_eq!(parse(&data).unwrap().display_name, "Räcer 東京");
        }
    }

    #[test]
    fn undecodable_text_fails() {
        let xml = package("");
        let without_bom = utf16(&xml, u16::to_le_bytes)[2..].to_vec();
        assert!(parse(&without_bom).is_err());
        let mut odd = utf16(&xml, u16::to_le_bytes);
        odd.pop();
        assert!(parse(&odd).is_err());
        assert!(parse(&[xml.as_bytes(), &[0xFF]].concat()).is_err());
    }

    #[test]
    fn names_match_in_any_case_and_with_any_prefix() {
        let manifest = parse(
            br#"<a:PACKAGE xmlns:a="x"><b:identity xmlns:Name="wrong" NAME="Contoso" version="1"/>
            <a:properties><c:displayname><![CDATA[A & B]]></c:displayname></a:properties></a:PACKAGE>"#,
        )
        .unwrap();
        assert_eq!(manifest.identity_name, "Contoso");
        assert_eq!(manifest.version, [1, 0, 0, 0]);
        assert_eq!(manifest.display_name, "A & B");
    }

    #[test]
    fn a_resource_reference_is_kept_and_recognized() {
        let manifest = parse_package(
            "<Properties><DisplayName>ms-resource:AppName</DisplayName></Properties>",
        );
        assert_eq!(manifest.display_name, "ms-resource:AppName");
        for name in ["ms-resource:AppName", "MS-Resources:a/b"] {
            assert!(is_resource_reference(name), "{name}");
        }
        for name in ["Contoso", "Contoso: ms-resource:x", "ms-resource"] {
            assert!(!is_resource_reference(name), "{name}");
        }
    }

    #[test]
    fn service_config_ids_have_an_order_and_malformed_ones_are_ignored() {
        let live = "11111111-2222-3333-4444-555555555555";
        let primary = "0c0a1b2c-3d4e-4f50-8a6b-7c8d9e0f1a2b";
        let both = format!(
            r#"<XboxLive PrimaryServiceConfigId="{primary}" ServiceConfigId="{live}"/>
            <ServiceConfigId>{primary}</ServiceConfigId>"#
        );
        let scid = parse_package(&both).scid.unwrap();
        assert_eq!(scid[..4], [0x11; 4]);
        let element = format!("<ServiceConfigId> {primary} </ServiceConfigId>");
        assert_eq!(parse_package(&element).scid, Some(SCID));
        let malformed = r#"<XboxLive ServiceConfigId="none" TitleId="123456789"/>"#;
        let manifest = parse_package(malformed);
        assert_eq!(manifest.scid, None);
        assert_eq!(manifest.title_id, None);
    }

    #[test]
    fn title_ids_are_up_to_eight_hex_digits() {
        assert_eq!(parse_title_id("0XFF"), Some(0xFF));
        assert_eq!(parse_title_id(" FFFFFFFF "), Some(u32::MAX));
        for text in ["", "0x", "+1", "xyz", "100000000"] {
            assert_eq!(parse_title_id(text), None, "{text:?}");
        }
    }

    #[test]
    fn versions_have_up_to_four_16_bit_parts() {
        assert_eq!(parse_version("1.2.3.65535"), Some([1, 2, 3, 65535]));
        assert_eq!(parse_version("7"), Some([7, 0, 0, 0]));
        for text in ["", "1.", "1.2.3.4.5", "1.65536", "1.+2", "1.a"] {
            assert_eq!(parse_version(text), None, "{text:?}");
            let xml = format!(r#"<Game><Identity Name="A" Version="{text}"/></Game>"#);
            assert!(parse(xml.as_bytes()).is_err(), "{text:?}");
        }
    }

    #[test]
    fn a_wrong_root_or_a_missing_identity_fails() {
        for xml in [
            "",
            "<Bundle><Identity Name=\"A\" Version=\"1.0\"/></Bundle>",
            "<Package/>",
            "<Package><Identity Version=\"1.0\"/></Package>",
            "<Package><Dependencies><Identity Name=\"A\"/></Dependencies></Package>",
        ] {
            assert!(parse(xml.as_bytes()).is_err(), "{xml}");
        }
    }

    #[test]
    fn malformed_xml_fails() {
        let good = package("");
        for xml in [
            good.trim_end_matches("</Package>").to_string(),
            format!("{good}{good}"),
            format!("{good}text"),
            package("<a></b>"),
            package("<a b=1/>"),
            package("<a b=\"1\" b=\"2\"/>"),
            package("<a>&amp</a>"),
            package("<a>&#0;</a>"),
        ] {
            assert!(parse(xml.as_bytes()).is_err(), "{xml}");
        }
    }

    #[test]
    fn a_dtd_entity_is_not_expanded() {
        let doctype = r#"<!DOCTYPE Package [<!ENTITY game "Contoso">]>"#;
        for body in ["<a>&game;</a>", "<a b=\"&game;\"/>"] {
            let xml = format!("{doctype}{}", package(body));
            assert!(parse(xml.as_bytes()).is_err(), "{body}");
        }
        assert!(parse(format!("{doctype}{}", package("")).as_bytes()).is_ok());
    }

    #[test]
    fn deep_nesting_fails_instead_of_growing() {
        let xml = package(&"<a>".repeat(100_000));
        assert!(parse(xml.as_bytes()).is_err());
    }
}
