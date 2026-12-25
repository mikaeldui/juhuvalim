use serde_json::Value;

struct Dimension {
    name: String,
    categories: Vec<Category>,
}

struct Category {
    label: String,
    unit: Option<String>,
}

pub struct Dataset {
    pub title: String,
    pub source: Option<String>,
    pub updated: Option<String>,
    dimensions: Vec<Dimension>,
    values: Value,
    status: Option<Value>,
    count: usize,
}

impl Dataset {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let json: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if json["class"] != "dataset" {
            return Err("Not a JSON-stat dataset".into());
        }
        let ids = json["id"].as_array().ok_or("Missing dimension IDs")?;
        let sizes = json["size"].as_array().ok_or("Missing dimension sizes")?;
        if ids.len() != sizes.len() {
            return Err("Dimension IDs and sizes do not match".into());
        }
        let mut count = 1usize;
        let mut dimensions = Vec::with_capacity(ids.len());
        for (id, size) in ids.iter().zip(sizes) {
            let id = id.as_str().ok_or("Invalid dimension ID")?;
            let size = size
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("Invalid dimension size")?;
            count = count.checked_mul(size).ok_or("Dataset is too large")?;
            let dimension = json["dimension"].get(id).ok_or("Missing dimension")?;
            let category = &dimension["category"];
            let mut codes = vec![None; size];
            match &category["index"] {
                Value::Array(index) if index.len() == size => {
                    for (position, code) in index.iter().enumerate() {
                        codes[position] =
                            Some(code.as_str().ok_or("Invalid category code")?.to_owned());
                    }
                }
                Value::Object(index) if index.len() == size => {
                    for (code, position) in index {
                        let position = position
                            .as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or("Invalid category position")?;
                        let slot = codes
                            .get_mut(position)
                            .ok_or("Category position out of range")?;
                        if slot.replace(code.clone()).is_some() {
                            return Err("Duplicate category position".into());
                        }
                    }
                }
                Value::Null if size == 1 => {
                    let labels = category["label"]
                        .as_object()
                        .ok_or("Missing category index")?;
                    if labels.len() != 1 {
                        return Err("Missing category index".into());
                    }
                    codes[0] = labels.keys().next().cloned();
                }
                _ => return Err("Invalid category index".into()),
            }
            let categories = codes
                .into_iter()
                .map(|code| {
                    let code = code.ok_or("Missing category position")?;
                    let label = category["label"]
                        .get(&code)
                        .and_then(Value::as_str)
                        .unwrap_or(&code)
                        .to_owned();
                    let unit = category["unit"]
                        .get(&code)
                        .and_then(|unit| unit["label"].as_str().or_else(|| unit.as_str()))
                        .map(str::to_owned);
                    Ok(Category { label, unit })
                })
                .collect::<Result<Vec<_>, &str>>()?;
            dimensions.push(Dimension {
                name: dimension["label"].as_str().unwrap_or(id).to_owned(),
                categories,
            });
        }
        let values = json.get("value").ok_or("Missing values")?;
        if !values.is_array() && !values.is_object() && !values.is_null() {
            return Err("Invalid values".into());
        }
        if let Some(array) = values.as_array()
            && array.len() != count
        {
            return Err("Value count does not match dimensions".into());
        }
        Ok(Self {
            title: json["label"].as_str().unwrap_or("Dataset").to_owned(),
            source: json["source"].as_str().map(str::to_owned),
            updated: json["updated"].as_str().map(str::to_owned),
            dimensions,
            values: values.clone(),
            status: json.get("status").cloned(),
            count,
        })
    }

    pub fn len(&self) -> usize {
        self.count
    }

    fn at(value: &Value, index: usize) -> Option<&Value> {
        match value {
            Value::Array(values) => values.get(index),
            Value::Object(values) => values.get(&index.to_string()),
            Value::String(_) => Some(value),
            _ => None,
        }
    }

    fn categories(&self, mut index: usize) -> Vec<&Category> {
        let mut categories = Vec::with_capacity(self.dimensions.len());
        for dimension in self.dimensions.iter().rev() {
            let len = dimension.categories.len();
            categories.push(&dimension.categories[index % len]);
            index /= len;
        }
        categories.reverse();
        categories
    }

    fn value(&self, index: usize) -> String {
        match Self::at(&self.values, index) {
            None | Some(Value::Null) => "Missing".into(),
            Some(Value::String(value)) => value.clone(),
            Some(value) => value.to_string(),
        }
    }

    pub fn summary(&self, index: usize) -> String {
        let labels = self
            .categories(index)
            .into_iter()
            .map(|c| c.label.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        format!("{}  │  {}", self.value(index), labels)
    }

    pub fn detail(&self, index: usize) -> String {
        let categories = self.categories(index);
        let units: Vec<&str> = categories
            .iter()
            .filter_map(|category| category.unit.as_deref())
            .collect();
        let unit = if units.is_empty() {
            String::new()
        } else {
            format!("  {}", units.join(" · "))
        };
        let mut text = format!("VALUE   {}{}\n", self.value(index), unit);
        if let Some(status) = self
            .status
            .as_ref()
            .and_then(|status| Self::at(status, index))
            && !status.is_null()
        {
            let status = status
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| status.to_string());
            text.push_str(&format!("STATUS  {status}\n"));
        }
        for (dimension, category) in self.dimensions.iter().zip(categories) {
            text.push_str(&format!("\n{}  ·  {}", dimension.name, category.label));
        }
        if let Some(source) = &self.source {
            text.push_str(&format!("\n\nSource  ·  {source}"));
        }
        if let Some(updated) = &self.updated {
            text.push_str(&format!("\nUpdated  ·  {updated}"));
        }
        text
    }
}
