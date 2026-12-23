//! Mercedes-Benz VINs from outside North America. Characters 4 to 9 are the
//! model number ("Baumuster"), such as 211.007, and the 10th is the steering
//! side, not the model year. NHTSA's data knows neither.

use crate::vin::VIN;

pub struct Baumuster {
    pub series: &'static str,
    /// The sales name and engine family, where the variant is in the table.
    pub variant: Option<(&'static str, &'static str)>,
    estate: bool,
}

impl Baumuster {
    /// Such as "E-Class W211 E 200 CDI".
    pub fn model(&self) -> String {
        let mut model = self.series.to_string();
        if self.estate {
            model = model.replace("W211", "S211 estate");
        }
        match self.variant {
            Some((name, _)) => format!("{model} {name}"),
            None => model,
        }
    }
}

fn series(code: &str) -> Option<&'static str> {
    Some(match code {
        "163" => "M-Class W163",
        "164" => "M-Class W164",
        "168" => "A-Class W168",
        "169" => "A-Class W169",
        "170" => "SLK R170",
        "171" => "SLK R171",
        "202" => "C-Class W202",
        "203" => "C-Class W203",
        "204" => "C-Class W204",
        "209" => "CLK C209",
        "210" => "E-Class W210",
        "211" => "E-Class W211",
        "212" => "E-Class W212",
        "219" => "CLS C219",
        "220" => "S-Class W220",
        "221" => "S-Class W221",
        "230" => "SL R230",
        "245" => "B-Class W245",
        _ => return None,
    })
}

/// W211 and S211, by the last two digits of the model number.
fn e_class(variant: &str) -> Option<(&'static str, &'static str)> {
    Some(match variant {
        "04" | "07" => ("E 200 CDI", "OM646"),
        "06" | "08" => ("E 220 CDI", "OM646"),
        "16" => ("E 270 CDI", "OM647"),
        "20" => ("E 280 CDI", "OM642"),
        "22" => ("E 320 CDI", "OM642"),
        "23" => ("E 280 CDI", "OM648"),
        "26" => ("E 320 CDI", "OM648"),
        "41" | "42" => ("E 200 Kompressor", "M271"),
        "52" => ("E 230", "M272"),
        "56" => ("E 350", "M272"),
        "65" => ("E 320", "M112"),
        _ => return None,
    })
}

impl VIN {
    pub fn mercedes_baumuster(&self) -> Option<Baumuster> {
        let vin = self.get_vin();
        if !["WDB", "WDD", "WDC"].contains(&vin.get(..3)?) {
            return None;
        }
        // North American VINs have letters here.
        let number = vin.get(3..9).filter(|n| n.bytes().all(|b| b.is_ascii_digit()))?;
        let code = &number[..3];
        let estate = code == "211" && number[3..].starts_with('2');
        Some(Baumuster {
            series: series(code)?,
            variant: (code == "211").then(|| e_class(&number[4..])).flatten(),
            estate,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::vin::VIN;

    // Made-up serial numbers.
    #[test]
    fn a_european_w211_is_named_from_its_model_number() {
        let vin = VIN::new("WDB2110071A000001").unwrap();
        assert_eq!(vin.get_vehicle_make().unwrap(), "Mercedes-Benz");
        assert_eq!(vin.get_vehicle_model().unwrap(), "E-Class W211 E 200 CDI");
        assert_eq!(vin.get_engine_model().unwrap(), "OM646");
        assert!(vin.get_model_year().is_err());
        let estate = VIN::new("WDB2112061A000001").unwrap();
        assert_eq!(estate.get_vehicle_model().unwrap(), "E-Class S211 estate E 220 CDI");
    }

    #[test]
    fn north_american_and_other_makes_are_left_to_nhtsa() {
        assert!(VIN::new("WDBUF56J06A000001").unwrap().mercedes_baumuster().is_none());
        assert!(VIN::new("WVWZZZ1KZ6W000001").unwrap().mercedes_baumuster().is_none());
    }
}
