use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Vsm {
    pub id: String,
    pub maatregel: String,
    #[serde(rename = "type")]
    pub type_field: Option<String>,
    pub versie: Option<String>,
    pub status: Option<String>,
    pub geldigheid_vanaf: Option<String>,
    pub tijdvak: Option<String>,
    #[serde(default)]
    pub periode_geldig: Vec<PeriodeGeldig>,
    pub stremming: Option<Stremming>,
    pub verstoord_gebied: Option<VerstoordGebied>,
    pub begrenzingspunt_uitval: Option<String>,
    #[serde(default)]
    pub bijzonderheden: Vec<Bijzonderheden>,
    pub opstart_kaders: Option<Vec<OpstartKader>>,
    pub omleidingsroute: Option<Vec<Omleidingsroute>>,
    pub reizigersdienst: Option<Vec<Reizigersdienst>>,
    pub treinwijzigingen: Option<Vec<Treinwijzigingen>>,
    pub situatie_omschrijving: Option<String>,
    pub regeling: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodeGeldig {
    pub dagnummer: i64,
    pub starttijd: String,
    pub eindtijd: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stremming {
    pub code: String,
    pub naam: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerstoordGebied {
    #[serde(default)]
    pub dienstregelpunten: Vec<Dienstregelpunten>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dienstregelpunten {
    pub code: String,
    pub volgnummer: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bijzonderheden {
    #[serde(rename = "type")]
    pub type_field: String,
    pub omschrijving: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpstartKader {
    pub volgorde: i64,
    pub treinserie: Option<String>,
    pub van: Option<String>,
    pub naar: Option<String>,
    pub richting: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Omleidingsroute {
    pub treinserie: Option<Treinserie>,
    #[serde(default)]
    pub omleidactiviteiten: Vec<Omleidactiviteiten>,
    pub toelichting: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Treinserie {
    pub beginnummer: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Omleidactiviteiten {
    pub dienstregelpunt_code: String,
    pub activiteit_soort: Option<String>,
    pub bup_tijd: Option<String>,
    pub volgnummer: i64,
    pub spoor: Option<String>,
    pub via_spoor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reizigersdienst {
    pub actie_soort: String,
    pub op_van: OpVan,
    pub naar: Naar,
    pub volgnummer: i64,
    pub toelichting: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpVan {
    pub dienstregelpunt: String,
    pub treinserie: Treinserie,
    #[serde(default)]
    pub activiteit_soort: String,
    pub bup_tijd: Option<String>,
    pub spoor: Option<String>,
    pub via_spoor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Naar {
    pub treinserie: Option<Treinserie>,
    #[serde(default)]
    pub activiteit_soort: String,
    pub bup_tijd: Option<String>,
    pub spoor: Option<String>,
    pub via_spoor: Option<String>,
    pub dienstregelpunt: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Treinwijzigingen {
    pub treinserie: Treinserie,
    pub richting: Option<String>,
    pub toelichting: Option<String>,
    pub op_dienstregelpunt: String,
    pub naar_dienstregelpunt: String,
    pub actiesoort: String,
    pub patroon_beweging: Option<String>,
    #[serde(default)]
    pub bup_tijd: Option<String>,
}
