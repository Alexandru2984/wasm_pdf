use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use serde::{Deserialize, Serialize};

use crate::crop::object_rectangle;
use crate::page_tree::materialize_page_attributes;
use crate::{Error, MAX_INPUT_BYTES, Result, load_document, save_document, validate_input_size};

/// Vector page imposition on fixed-size sheets, in PDF points.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct NupOptions {
    pub columns: u8,
    pub rows: u8,
    pub width: f32,
    pub height: f32,
    pub margin: f32,
    pub gap: f32,
}

impl Default for NupOptions {
    fn default() -> Self {
        Self {
            columns: 2,
            rows: 1,
            width: 842.0,
            height: 595.0,
            margin: 18.0,
            gap: 12.0,
        }
    }
}

/// Place source page content in a row-major grid of vector Form `XObjects`.
/// The new sheets contain page content only; interactive annotations, form
/// fields, original navigation and document-level actions are discarded.
///
/// # Errors
///
/// Returns an error for invalid sheet geometry, page boxes/rotation, invalid
/// contents, oversized input or decoded content, or serialization failure.
pub fn nup(document: &[u8], options: &NupOptions) -> Result<Vec<u8>> {
    validate_input_size([document])?;
    let (cell_width, cell_height) = cell_dimensions(options)?;
    let mut output = load_document(document, 0)?;
    let source_pages = output.get_pages().into_iter().collect::<Vec<_>>();
    let pages_id = output.new_object_id();
    let mut sheets = Vec::new();
    let per_sheet = usize::from(options.columns) * usize::from(options.rows);
    let mut remaining = MAX_INPUT_BYTES;

    for chunk in source_pages.chunks(per_sheet) {
        let mut xobjects = Dictionary::new();
        let mut operations = Vec::new();
        for (index, &(page_number, page_id)) in chunk.iter().enumerate() {
            let (form, matrix, width, height) =
                page_form(&output, page_id, page_number, &mut remaining)?;
            let name = format!("P{index}").into_bytes();
            xobjects.set(name.clone(), output.add_object(form));
            let column = u8::try_from(index % usize::from(options.columns)).unwrap_or_default();
            let row = u8::try_from(index / usize::from(options.columns)).unwrap_or_default();
            let scale = (cell_width / width).min(cell_height / height);
            let offset_x = options.margin
                + f32::from(column) * (cell_width + options.gap)
                + (cell_width - width * scale) / 2.0;
            let offset_y = options.height
                - options.margin
                - cell_height
                - f32::from(row) * (cell_height + options.gap)
                + (cell_height - height * scale) / 2.0;
            let mut transform = matrix.map(|value| value * scale);
            transform[4] += offset_x;
            transform[5] += offset_y;
            if transform.iter().any(|value| !value.is_finite()) {
                return Err(invalid("page transform is out of range"));
            }
            operations.extend([
                Operation::new("q", vec![]),
                Operation::new("cm", transform.into_iter().map(Object::from).collect()),
                Operation::new("Do", vec![Object::Name(name)]),
                Operation::new("Q", vec![]),
            ]);
        }
        let content = Content { operations }
            .encode()
            .map_err(|error| invalid(error.to_string()))?;
        let contents = output.add_object(Stream::new(Dictionary::new(), content));
        let sheet = output.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), options.width.into(), options.height.into()],
            "Resources" => dictionary! { "XObject" => xobjects },
            "Contents" => contents,
        });
        sheets.push(Object::Reference(sheet));
    }

    output.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => i64::try_from(sheets.len()).map_err(|_| invalid("too many sheets"))?,
            "Kids" => sheets,
        }),
    );
    let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages_id };
    // Layer visibility configuration is part of the visual source content.
    if let Ok(properties) = output
        .catalog()
        .and_then(|catalog| catalog.get(b"OCProperties"))
    {
        catalog.set("OCProperties", properties.clone());
    }
    let catalog = output.add_object(catalog);
    if output.version.as_str() < "1.7" {
        "1.7".clone_into(&mut output.version);
    }
    output.trailer.set("Root", catalog);
    output.prune_objects();
    output.renumber_objects();
    save_document(&mut output)
}

fn cell_dimensions(options: &NupOptions) -> Result<(f32, f32)> {
    if !(1..=4).contains(&options.columns)
        || !(1..=4).contains(&options.rows)
        || options.columns * options.rows < 2
    {
        return Err(invalid("use a grid between 1×2 and 4×4"));
    }
    if ![options.width, options.height]
        .iter()
        .all(|value| (72.0..=2880.0).contains(value))
        || ![options.margin, options.gap]
            .iter()
            .all(|value| (0.0..=1440.0).contains(value))
    {
        return Err(invalid("invalid sheet dimensions, margin or gap"));
    }
    let columns = f32::from(options.columns);
    let rows = f32::from(options.rows);
    let width = (options.width - 2.0 * options.margin - (columns - 1.0) * options.gap) / columns;
    let height = (options.height - 2.0 * options.margin - (rows - 1.0) * options.gap) / rows;
    if width < 1.0 || height < 1.0 {
        return Err(invalid("margin and gap leave no room for pages"));
    }
    Ok((width, height))
}

struct PageGeometry {
    bbox: Vec<Object>,
    matrix: [f32; 6],
    width: f32,
    height: f32,
}

fn page_geometry(document: &Document, page: &Dictionary, page_number: u32) -> Result<PageGeometry> {
    let media = object_rectangle(
        document,
        page.get(b"MediaBox")
            .map_err(|_| invalid("missing MediaBox"))?,
        page_number,
    )?;
    let crop = match page.get(b"CropBox") {
        Ok(value) => object_rectangle(document, value, page_number)?,
        Err(_) => media,
    };
    let left = media.left.max(crop.left);
    let bottom = media.bottom.max(crop.bottom);
    let right = media.right.min(crop.right);
    let top = media.top.min(crop.top);
    let box_width = right - left;
    let box_height = top - bottom;
    if !box_width.is_finite() || !box_height.is_finite() || box_width <= 0.0 || box_height <= 0.0 {
        return Err(invalid("page has an empty or invalid visible box"));
    }
    let rotation = match page.get(b"Rotate") {
        Ok(value) => document
            .dereference(value)
            .and_then(|(_, value)| value.as_i64())
            .map_err(|_| invalid("invalid page rotation"))?
            .rem_euclid(360),
        Err(_) => 0,
    };
    let (matrix, width, height) = match rotation {
        0 => ([1.0, 0.0, 0.0, 1.0, -left, -bottom], box_width, box_height),
        90 => ([0.0, -1.0, 1.0, 0.0, -bottom, right], box_height, box_width),
        180 => ([-1.0, 0.0, 0.0, -1.0, right, top], box_width, box_height),
        270 => ([0.0, 1.0, -1.0, 0.0, top, -left], box_height, box_width),
        _ => return Err(invalid("page rotation must be a multiple of 90 degrees")),
    };
    Ok(PageGeometry {
        bbox: vec![left.into(), bottom.into(), right.into(), top.into()],
        matrix,
        width,
        height,
    })
}

fn page_form(
    document: &Document,
    page_id: ObjectId,
    page_number: u32,
    remaining: &mut usize,
) -> Result<(Stream, [f32; 6], f32, f32)> {
    let page = document
        .get_dictionary(page_id)
        .map_err(|error| invalid(error.to_string()))?;
    let page = materialize_page_attributes(document, page);
    let geometry = page_geometry(document, &page, page_number)?;
    let resources = match page.get(b"Resources") {
        Ok(value) => {
            document
                .dereference(value)
                .and_then(|(_, value)| value.as_dict())
                .map_err(|error| invalid(error.to_string()))?;
            value.clone()
        }
        Err(_) => Object::Dictionary(Dictionary::new()),
    };
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "FormType" => 1,
        "BBox" => geometry.bbox,
        "Resources" => resources,
    };
    if let Ok(group) = page.get(b"Group") {
        dict.set("Group", group.clone());
    }
    let mut content = Vec::new();
    if let Ok(value) = page.get(b"Contents") {
        let (_, value) = document
            .dereference(value)
            .map_err(|error| invalid(error.to_string()))?;
        let streams = match value {
            Object::Array(items) => items.as_slice(),
            Object::Null => &[],
            other => std::slice::from_ref(other),
        };
        for item in streams {
            let stream = document
                .dereference(item)
                .and_then(|(_, value)| value.as_stream())
                .map_err(|error| invalid(error.to_string()))?;
            let data = stream
                .get_plain_content_with_limit(*remaining)
                .map_err(|error| invalid(error.to_string()))?;
            *remaining = remaining
                .checked_sub(data.len() + 1)
                .ok_or_else(|| invalid("decoded page content exceeds the memory budget"))?;
            content.extend(data);
            content.push(b'\n');
        }
    }
    let mut form = Stream::new(dict, content);
    form.compress()
        .map_err(|error| invalid(error.to_string()))?;
    Ok((form, geometry.matrix, geometry.width, geometry.height))
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidNup {
        reason: reason.into(),
    }
}
