//! Global ISO 3166-1 country catalog, state/province subdivisions,
//! country-aware postcode validation, localized address formatting,
//! and WooCommerce 9.x `/data/countries` & `/data/continents` serialization.

use crate::cart::Address;
use serde_json::{Value as JsonValue, json};

/// Static descriptor for an ISO 3166-1 alpha-2 country/territory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountryInfo {
    pub code: &'static str,
    pub name: &'static str,
    pub continent: &'static str,
    pub currency: &'static str,
    pub postcode_label: &'static str,
}

/// Static descriptor for a country subdivision (state, province, prefecture, canton, county).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateInfo {
    pub code: &'static str,
    pub name: &'static str,
}

const fn country(
    code: &'static str,
    name: &'static str,
    continent: &'static str,
    currency: &'static str,
    postcode_label: &'static str,
) -> CountryInfo {
    CountryInfo {
        code,
        name,
        continent,
        currency,
        postcode_label,
    }
}

const fn state(code: &'static str, name: &'static str) -> StateInfo {
    StateInfo { code, name }
}

/// All 249 ISO 3166-1 alpha-2 countries and territories, sorted alphabetically by name.
const COUNTRIES: &[CountryInfo] = &[
    country("AF", "Afghanistan", "AS", "AFN", "Postal code"),
    country("AX", "Åland Islands", "EU", "EUR", "Postcode"),
    country("AL", "Albania", "EU", "ALL", "Postal code"),
    country("DZ", "Algeria", "AF", "DZD", "Postal code"),
    country("AS", "American Samoa", "OC", "USD", "ZIP Code"),
    country("AD", "Andorra", "EU", "EUR", "Postal code"),
    country("AO", "Angola", "AF", "AOA", "Postal code"),
    country("AI", "Anguilla", "NA", "XCD", "Postcode"),
    country("AQ", "Antarctica", "AN", "USD", "Postal code"),
    country("AG", "Antigua and Barbuda", "NA", "XCD", "Postal code"),
    country("AR", "Argentina", "SA", "ARS", "Postal code"),
    country("AM", "Armenia", "AS", "AMD", "Postal code"),
    country("AW", "Aruba", "NA", "AWG", "Postal code"),
    country("AU", "Australia", "OC", "AUD", "Postcode"),
    country("AT", "Austria", "EU", "EUR", "Postcode"),
    country("AZ", "Azerbaijan", "AS", "AZN", "Postal code"),
    country("BS", "Bahamas", "NA", "BSD", "Postal code"),
    country("BH", "Bahrain", "AS", "BHD", "Postal code"),
    country("BD", "Bangladesh", "AS", "BDT", "Postcode"),
    country("BB", "Barbados", "NA", "BBD", "Postal code"),
    country("BY", "Belarus", "EU", "BYN", "Postal code"),
    country("BE", "Belgium", "EU", "EUR", "Postcode"),
    country("BZ", "Belize", "NA", "BZD", "Postal code"),
    country("BJ", "Benin", "AF", "XOF", "Postal code"),
    country("BM", "Bermuda", "NA", "BMD", "Postal code"),
    country("BT", "Bhutan", "AS", "BTN", "Postal code"),
    country("BO", "Bolivia", "SA", "BOB", "Postal code"),
    country(
        "BQ",
        "Bonaire, Sint Eustatius and Saba",
        "NA",
        "USD",
        "Postal code",
    ),
    country("BA", "Bosnia and Herzegovina", "EU", "BAM", "Postal code"),
    country("BW", "Botswana", "AF", "BWP", "Postal code"),
    country("BV", "Bouvet Island", "AN", "NOK", "Postcode"),
    country("BR", "Brazil", "SA", "BRL", "Postal code"),
    country(
        "IO",
        "British Indian Ocean Territory",
        "AS",
        "USD",
        "Postcode",
    ),
    country("VG", "British Virgin Islands", "NA", "USD", "Postal code"),
    country("BN", "Brunei", "AS", "BND", "Postcode"),
    country("BG", "Bulgaria", "EU", "BGN", "Postcode"),
    country("BF", "Burkina Faso", "AF", "XOF", "Postal code"),
    country("BI", "Burundi", "AF", "BIF", "Postal code"),
    country("CV", "Cabo Verde", "AF", "CVE", "Postal code"),
    country("KH", "Cambodia", "AS", "KHR", "Postal code"),
    country("CM", "Cameroon", "AF", "XAF", "Postal code"),
    country("CA", "Canada", "NA", "CAD", "Postal code"),
    country("KY", "Cayman Islands", "NA", "KYD", "Postal code"),
    country("CF", "Central African Republic", "AF", "XAF", "Postal code"),
    country("TD", "Chad", "AF", "XAF", "Postal code"),
    country("CL", "Chile", "SA", "CLP", "Postal code"),
    country("CN", "China", "AS", "CNY", "Postal code"),
    country("CX", "Christmas Island", "AS", "AUD", "Postcode"),
    country("CC", "Cocos (Keeling) Islands", "AS", "AUD", "Postcode"),
    country("CO", "Colombia", "SA", "COP", "Postal code"),
    country("KM", "Comoros", "AF", "KMF", "Postal code"),
    country("CG", "Congo (Brazzaville)", "AF", "XAF", "Postal code"),
    country("CD", "Congo (Kinshasa)", "AF", "CDF", "Postal code"),
    country("CK", "Cook Islands", "OC", "NZD", "Postcode"),
    country("CR", "Costa Rica", "NA", "CRC", "Postal code"),
    country("CI", "Côte d'Ivoire", "AF", "XOF", "Postal code"),
    country("HR", "Croatia", "EU", "EUR", "Postcode"),
    country("CU", "Cuba", "NA", "CUP", "Postal code"),
    country("CW", "Curaçao", "NA", "ANG", "Postal code"),
    country("CY", "Cyprus", "EU", "EUR", "Postcode"),
    country("CZ", "Czech Republic", "EU", "CZK", "Postcode"),
    country("DK", "Denmark", "EU", "DKK", "Postcode"),
    country("DJ", "Djibouti", "AF", "DJF", "Postal code"),
    country("DM", "Dominica", "NA", "XCD", "Postal code"),
    country("DO", "Dominican Republic", "NA", "DOP", "Postal code"),
    country("EC", "Ecuador", "SA", "USD", "Postal code"),
    country("EG", "Egypt", "AF", "EGP", "Postal code"),
    country("SV", "El Salvador", "NA", "USD", "Postal code"),
    country("GQ", "Equatorial Guinea", "AF", "XAF", "Postal code"),
    country("ER", "Eritrea", "AF", "ERN", "Postal code"),
    country("EE", "Estonia", "EU", "EUR", "Postcode"),
    country("SZ", "Eswatini", "AF", "SZL", "Postal code"),
    country("ET", "Ethiopia", "AF", "ETB", "Postal code"),
    country("FK", "Falkland Islands", "SA", "FKP", "Postcode"),
    country("FO", "Faroe Islands", "EU", "DKK", "Postcode"),
    country("FJ", "Fiji", "OC", "FJD", "Postal code"),
    country("FI", "Finland", "EU", "EUR", "Postcode"),
    country("FR", "France", "EU", "EUR", "Postal code"),
    country("GF", "French Guiana", "SA", "EUR", "Postal code"),
    country("PF", "French Polynesia", "OC", "XPF", "Postal code"),
    country(
        "TF",
        "French Southern Territories",
        "AN",
        "EUR",
        "Postal code",
    ),
    country("GA", "Gabon", "AF", "XAF", "Postal code"),
    country("GM", "Gambia", "AF", "GMD", "Postal code"),
    country("GE", "Georgia", "AS", "GEL", "Postal code"),
    country("DE", "Germany", "EU", "EUR", "Postcode"),
    country("GH", "Ghana", "AF", "GHS", "Postal code"),
    country("GI", "Gibraltar", "EU", "GIP", "Postcode"),
    country("GR", "Greece", "EU", "EUR", "Postcode"),
    country("GL", "Greenland", "NA", "DKK", "Postcode"),
    country("GD", "Grenada", "NA", "XCD", "Postal code"),
    country("GP", "Guadeloupe", "NA", "EUR", "Postal code"),
    country("GU", "Guam", "OC", "USD", "ZIP Code"),
    country("GT", "Guatemala", "NA", "GTQ", "Postal code"),
    country("GG", "Guernsey", "EU", "GBP", "Postcode"),
    country("GN", "Guinea", "AF", "GNF", "Postal code"),
    country("GW", "Guinea-Bissau", "AF", "XOF", "Postal code"),
    country("GY", "Guyana", "SA", "GYD", "Postal code"),
    country("HT", "Haiti", "NA", "HTG", "Postal code"),
    country(
        "HM",
        "Heard Island and McDonald Islands",
        "AN",
        "AUD",
        "Postcode",
    ),
    country("HN", "Honduras", "NA", "HNL", "Postal code"),
    country("HK", "Hong Kong", "AS", "HKD", "Postal code"),
    country("HU", "Hungary", "EU", "HUF", "Postcode"),
    country("IS", "Iceland", "EU", "ISK", "Postcode"),
    country("IN", "India", "AS", "INR", "PIN"),
    country("ID", "Indonesia", "AS", "IDR", "Postcode"),
    country("IR", "Iran", "AS", "IRR", "Postal code"),
    country("IQ", "Iraq", "AS", "IQD", "Postal code"),
    country("IE", "Ireland", "EU", "EUR", "Eircode"),
    country("IM", "Isle of Man", "EU", "GBP", "Postcode"),
    country("IL", "Israel", "AS", "ILS", "Postal code"),
    country("IT", "Italy", "EU", "EUR", "Postal code"),
    country("JM", "Jamaica", "NA", "JMD", "Postal code"),
    country("JP", "Japan", "AS", "JPY", "Postal code"),
    country("JE", "Jersey", "EU", "GBP", "Postcode"),
    country("JO", "Jordan", "AS", "JOD", "Postal code"),
    country("KZ", "Kazakhstan", "AS", "KZT", "Postal code"),
    country("KE", "Kenya", "AF", "KES", "Postal code"),
    country("KI", "Kiribati", "OC", "AUD", "Postal code"),
    country("KW", "Kuwait", "AS", "KWD", "Postal code"),
    country("KG", "Kyrgyzstan", "AS", "KGS", "Postal code"),
    country("LA", "Laos", "AS", "LAK", "Postal code"),
    country("LV", "Latvia", "EU", "EUR", "Postcode"),
    country("LB", "Lebanon", "AS", "LBP", "Postal code"),
    country("LS", "Lesotho", "AF", "LSL", "Postal code"),
    country("LR", "Liberia", "AF", "LRD", "Postal code"),
    country("LY", "Libya", "AF", "LYD", "Postal code"),
    country("LI", "Liechtenstein", "EU", "CHF", "Postcode"),
    country("LT", "Lithuania", "EU", "EUR", "Postcode"),
    country("LU", "Luxembourg", "EU", "EUR", "Postcode"),
    country("MO", "Macao", "AS", "MOP", "Postal code"),
    country("MG", "Madagascar", "AF", "MGA", "Postal code"),
    country("MW", "Malawi", "AF", "MWK", "Postal code"),
    country("MY", "Malaysia", "AS", "MYR", "Postcode"),
    country("MV", "Maldives", "AS", "MVR", "Postal code"),
    country("ML", "Mali", "AF", "XOF", "Postal code"),
    country("MT", "Malta", "EU", "EUR", "Postcode"),
    country("MH", "Marshall Islands", "OC", "USD", "ZIP Code"),
    country("MQ", "Martinique", "NA", "EUR", "Postal code"),
    country("MR", "Mauritania", "AF", "MRU", "Postal code"),
    country("MU", "Mauritius", "AF", "MUR", "Postal code"),
    country("YT", "Mayotte", "AF", "EUR", "Postal code"),
    country("MX", "Mexico", "NA", "MXN", "Postal code"),
    country("FM", "Micronesia", "OC", "USD", "ZIP Code"),
    country("MD", "Moldova", "EU", "MDL", "Postal code"),
    country("MC", "Monaco", "EU", "EUR", "Postal code"),
    country("MN", "Mongolia", "AS", "MNT", "Postal code"),
    country("ME", "Montenegro", "EU", "EUR", "Postcode"),
    country("MS", "Montserrat", "NA", "XCD", "Postal code"),
    country("MA", "Morocco", "AF", "MAD", "Postal code"),
    country("MZ", "Mozambique", "AF", "MZN", "Postal code"),
    country("MM", "Myanmar", "AS", "MMK", "Postal code"),
    country("NA", "Namibia", "AF", "NAD", "Postal code"),
    country("NR", "Nauru", "OC", "AUD", "Postal code"),
    country("NP", "Nepal", "AS", "NPR", "Postal code"),
    country("NL", "Netherlands", "EU", "EUR", "Postcode"),
    country("NC", "New Caledonia", "OC", "XPF", "Postal code"),
    country("NZ", "New Zealand", "OC", "NZD", "Postcode"),
    country("NI", "Nicaragua", "NA", "NIO", "Postal code"),
    country("NE", "Niger", "AF", "XOF", "Postal code"),
    country("NG", "Nigeria", "AF", "NGN", "Postcode"),
    country("NU", "Niue", "OC", "NZD", "Postcode"),
    country("NF", "Norfolk Island", "OC", "AUD", "Postcode"),
    country("KP", "North Korea", "AS", "KPW", "Postal code"),
    country("MK", "North Macedonia", "EU", "MKD", "Postcode"),
    country("MP", "Northern Mariana Islands", "OC", "USD", "ZIP Code"),
    country("NO", "Norway", "EU", "NOK", "Postcode"),
    country("OM", "Oman", "AS", "OMR", "Postal code"),
    country("PK", "Pakistan", "AS", "PKR", "Postcode"),
    country("PW", "Palau", "OC", "USD", "ZIP Code"),
    country("PS", "Palestinian Territory", "AS", "ILS", "Postal code"),
    country("PA", "Panama", "NA", "PAB", "Postal code"),
    country("PG", "Papua New Guinea", "OC", "PGK", "Postcode"),
    country("PY", "Paraguay", "SA", "PYG", "Postal code"),
    country("PE", "Peru", "SA", "PEN", "Postal code"),
    country("PH", "Philippines", "AS", "PHP", "ZIP Code"),
    country("PN", "Pitcairn", "OC", "NZD", "Postcode"),
    country("PL", "Poland", "EU", "PLN", "Postcode"),
    country("PT", "Portugal", "EU", "EUR", "Postcode"),
    country("PR", "Puerto Rico", "NA", "USD", "ZIP Code"),
    country("QA", "Qatar", "AS", "QAR", "Postal code"),
    country("RE", "Réunion", "AF", "EUR", "Postal code"),
    country("RO", "Romania", "EU", "RON", "Postcode"),
    country("RU", "Russia", "EU", "RUB", "Postal code"),
    country("RW", "Rwanda", "AF", "RWF", "Postal code"),
    country("BL", "Saint Barthélemy", "NA", "EUR", "Postal code"),
    country("SH", "Saint Helena", "AF", "SHP", "Postcode"),
    country("KN", "Saint Kitts and Nevis", "NA", "XCD", "Postal code"),
    country("LC", "Saint Lucia", "NA", "XCD", "Postal code"),
    country(
        "MF",
        "Saint Martin (French part)",
        "NA",
        "EUR",
        "Postal code",
    ),
    country(
        "PM",
        "Saint Pierre and Miquelon",
        "NA",
        "EUR",
        "Postal code",
    ),
    country(
        "VC",
        "Saint Vincent and the Grenadines",
        "NA",
        "XCD",
        "Postal code",
    ),
    country("WS", "Samoa", "OC", "WST", "Postal code"),
    country("SM", "San Marino", "EU", "EUR", "Postal code"),
    country("ST", "São Tomé and Príncipe", "AF", "STN", "Postal code"),
    country("SA", "Saudi Arabia", "AS", "SAR", "Postal code"),
    country("SN", "Senegal", "AF", "XOF", "Postal code"),
    country("RS", "Serbia", "EU", "RSD", "Postal code"),
    country("SC", "Seychelles", "AF", "SCR", "Postal code"),
    country("SL", "Sierra Leone", "AF", "SLE", "Postal code"),
    country("SG", "Singapore", "AS", "SGD", "Postcode"),
    country(
        "SX",
        "Sint Maarten (Dutch part)",
        "NA",
        "ANG",
        "Postal code",
    ),
    country("SK", "Slovakia", "EU", "EUR", "Postcode"),
    country("SI", "Slovenia", "EU", "EUR", "Postcode"),
    country("SB", "Solomon Islands", "OC", "SBD", "Postal code"),
    country("SO", "Somalia", "AF", "SOS", "Postal code"),
    country("ZA", "South Africa", "AF", "ZAR", "Postcode"),
    country(
        "GS",
        "South Georgia/Sandwich Islands",
        "AN",
        "GBP",
        "Postcode",
    ),
    country("KR", "South Korea", "AS", "KRW", "Postal code"),
    country("SS", "South Sudan", "AF", "SSP", "Postal code"),
    country("ES", "Spain", "EU", "EUR", "Postal code"),
    country("LK", "Sri Lanka", "AS", "LKR", "Postal code"),
    country("SD", "Sudan", "AF", "SDG", "Postal code"),
    country("SR", "Suriname", "SA", "SRD", "Postal code"),
    country("SJ", "Svalbard and Jan Mayen", "EU", "NOK", "Postcode"),
    country("SE", "Sweden", "EU", "SEK", "Postcode"),
    country("CH", "Switzerland", "EU", "CHF", "Postcode"),
    country("SY", "Syria", "AS", "SYP", "Postal code"),
    country("TW", "Taiwan", "AS", "TWD", "Postal code"),
    country("TJ", "Tajikistan", "AS", "TJS", "Postal code"),
    country("TZ", "Tanzania", "AF", "TZS", "Postal code"),
    country("TH", "Thailand", "AS", "THB", "Postal code"),
    country("TL", "Timor-Leste", "AS", "USD", "Postal code"),
    country("TG", "Togo", "AF", "XOF", "Postal code"),
    country("TK", "Tokelau", "OC", "NZD", "Postal code"),
    country("TO", "Tonga", "OC", "TOP", "Postal code"),
    country("TT", "Trinidad and Tobago", "NA", "TTD", "Postal code"),
    country("TN", "Tunisia", "AF", "TND", "Postal code"),
    country("TR", "Turkey", "AS", "TRY", "Postal code"),
    country("TM", "Turkmenistan", "AS", "TMT", "Postal code"),
    country("TC", "Turks and Caicos Islands", "NA", "USD", "Postcode"),
    country("TV", "Tuvalu", "OC", "AUD", "Postal code"),
    country("VI", "U.S. Virgin Islands", "NA", "USD", "ZIP Code"),
    country("UG", "Uganda", "AF", "UGX", "Postal code"),
    country("UA", "Ukraine", "EU", "UAH", "Postal code"),
    country("AE", "United Arab Emirates", "AS", "AED", "Postal code"),
    country("GB", "United Kingdom (UK)", "EU", "GBP", "Postcode"),
    country("US", "United States (US)", "NA", "USD", "ZIP Code"),
    country(
        "UM",
        "United States (US) Minor Outlying Islands",
        "OC",
        "USD",
        "ZIP Code",
    ),
    country("UY", "Uruguay", "SA", "UYU", "Postal code"),
    country("UZ", "Uzbekistan", "AS", "UZS", "Postal code"),
    country("VU", "Vanuatu", "OC", "VUV", "Postal code"),
    country("VA", "Vatican", "EU", "EUR", "Postal code"),
    country("VE", "Venezuela", "SA", "VES", "Postal code"),
    country("VN", "Vietnam", "AS", "VND", "Postal code"),
    country("WF", "Wallis and Futuna", "OC", "XPF", "Postal code"),
    country("EH", "Western Sahara", "AF", "MAD", "Postal code"),
    country("YE", "Yemen", "AS", "YER", "Postal code"),
    country("ZM", "Zambia", "AF", "ZMW", "Postal code"),
    country("ZW", "Zimbabwe", "AF", "ZWL", "Postal code"),
];

const CONTINENTS: &[(&str, &str)] = &[
    ("AF", "Africa"),
    ("AN", "Antarctica"),
    ("AS", "Asia"),
    ("EU", "Europe"),
    ("NA", "North America"),
    ("OC", "Oceania"),
    ("SA", "South America"),
];

const STATES_US: &[StateInfo] = &[
    state("AL", "Alabama"),
    state("AK", "Alaska"),
    state("AZ", "Arizona"),
    state("AR", "Arkansas"),
    state("CA", "California"),
    state("CO", "Colorado"),
    state("CT", "Connecticut"),
    state("DE", "Delaware"),
    state("DC", "District of Columbia"),
    state("FL", "Florida"),
    state("GA", "Georgia"),
    state("HI", "Hawaii"),
    state("ID", "Idaho"),
    state("IL", "Illinois"),
    state("IN", "Indiana"),
    state("IA", "Iowa"),
    state("KS", "Kansas"),
    state("KY", "Kentucky"),
    state("LA", "Louisiana"),
    state("ME", "Maine"),
    state("MD", "Maryland"),
    state("MA", "Massachusetts"),
    state("MI", "Michigan"),
    state("MN", "Minnesota"),
    state("MS", "Mississippi"),
    state("MO", "Missouri"),
    state("MT", "Montana"),
    state("NE", "Nebraska"),
    state("NV", "Nevada"),
    state("NH", "New Hampshire"),
    state("NJ", "New Jersey"),
    state("NM", "New Mexico"),
    state("NY", "New York"),
    state("NC", "North Carolina"),
    state("ND", "North Dakota"),
    state("OH", "Ohio"),
    state("OK", "Oklahoma"),
    state("OR", "Oregon"),
    state("PA", "Pennsylvania"),
    state("RI", "Rhode Island"),
    state("SC", "South Carolina"),
    state("SD", "South Dakota"),
    state("TN", "Tennessee"),
    state("TX", "Texas"),
    state("UT", "Utah"),
    state("VT", "Vermont"),
    state("VA", "Virginia"),
    state("WA", "Washington"),
    state("WV", "West Virginia"),
    state("WI", "Wisconsin"),
    state("WY", "Wyoming"),
    state("AA", "Armed Forces (AA)"),
    state("AE", "Armed Forces (AE)"),
    state("AP", "Armed Forces (AP)"),
    state("AS", "American Samoa"),
    state("GU", "Guam"),
    state("MP", "Northern Mariana Islands"),
    state("PR", "Puerto Rico"),
    state("VI", "U.S. Virgin Islands"),
];

const STATES_CA: &[StateInfo] = &[
    state("AB", "Alberta"),
    state("BC", "British Columbia"),
    state("MB", "Manitoba"),
    state("NB", "New Brunswick"),
    state("NL", "Newfoundland and Labrador"),
    state("NT", "Northwest Territories"),
    state("NS", "Nova Scotia"),
    state("NU", "Nunavut"),
    state("ON", "Ontario"),
    state("PE", "Prince Edward Island"),
    state("QC", "Quebec"),
    state("SK", "Saskatchewan"),
    state("YT", "Yukon Territory"),
];

const STATES_AU: &[StateInfo] = &[
    state("ACT", "Australian Capital Territory"),
    state("NSW", "New South Wales"),
    state("NT", "Northern Territory"),
    state("QLD", "Queensland"),
    state("SA", "South Australia"),
    state("TAS", "Tasmania"),
    state("VIC", "Victoria"),
    state("WA", "Western Australia"),
];

const STATES_NZ: &[StateInfo] = &[
    state("NTL", "Northland"),
    state("AUK", "Auckland"),
    state("WKO", "Waikato"),
    state("BOP", "Bay of Plenty"),
    state("TKI", "Taranaki"),
    state("GIS", "Gisborne"),
    state("HKB", "Hawke's Bay"),
    state("MWT", "Manawatu-Wanganui"),
    state("WGN", "Wellington"),
    state("NSN", "Nelson"),
    state("MBH", "Marlborough"),
    state("TAS", "Tasman"),
    state("WTC", "West Coast"),
    state("CAN", "Canterbury"),
    state("OTA", "Otago"),
    state("STL", "Southland"),
];

const STATES_DE: &[StateInfo] = &[
    state("DE-BW", "Baden-Württemberg"),
    state("DE-BY", "Bavaria"),
    state("DE-BE", "Berlin"),
    state("DE-BB", "Brandenburg"),
    state("DE-HB", "Bremen"),
    state("DE-HH", "Hamburg"),
    state("DE-HE", "Hesse"),
    state("DE-MV", "Mecklenburg-Vorpommern"),
    state("DE-NI", "Lower Saxony"),
    state("DE-NW", "North Rhine-Westphalia"),
    state("DE-RP", "Rhineland-Palatinate"),
    state("DE-SL", "Saarland"),
    state("DE-SN", "Saxony"),
    state("DE-ST", "Saxony-Anhalt"),
    state("DE-SH", "Schleswig-Holstein"),
    state("DE-TH", "Thuringia"),
];

const STATES_IN: &[StateInfo] = &[
    state("AP", "Andhra Pradesh"),
    state("AR", "Arunachal Pradesh"),
    state("AS", "Assam"),
    state("BR", "Bihar"),
    state("CT", "Chhattisgarh"),
    state("GA", "Goa"),
    state("GJ", "Gujarat"),
    state("HR", "Haryana"),
    state("HP", "Himachal Pradesh"),
    state("JH", "Jharkhand"),
    state("KA", "Karnataka"),
    state("KL", "Kerala"),
    state("LA", "Ladakh"),
    state("MP", "Madhya Pradesh"),
    state("MH", "Maharashtra"),
    state("MN", "Manipur"),
    state("ML", "Meghalaya"),
    state("MZ", "Mizoram"),
    state("NL", "Nagaland"),
    state("OR", "Odisha"),
    state("PB", "Punjab"),
    state("RJ", "Rajasthan"),
    state("SK", "Sikkim"),
    state("TN", "Tamil Nadu"),
    state("TS", "Telangana"),
    state("TR", "Tripura"),
    state("UK", "Uttarakhand"),
    state("UP", "Uttar Pradesh"),
    state("WB", "West Bengal"),
    state("AN", "Andaman and Nicobar Islands"),
    state("CH", "Chandigarh"),
    state("DN", "Dadra and Nagar Haveli and Daman and Diu"),
    state("DL", "Delhi"),
    state("JK", "Jammu and Kashmir"),
    state("LD", "Lakshadweep"),
    state("PY", "Puducherry"),
];

const STATES_BR: &[StateInfo] = &[
    state("AC", "Acre"),
    state("AL", "Alagoas"),
    state("AP", "Amapá"),
    state("AM", "Amazonas"),
    state("BA", "Bahia"),
    state("CE", "Ceará"),
    state("DF", "Distrito Federal"),
    state("ES", "Espírito Santo"),
    state("GO", "Goiás"),
    state("MA", "Maranhão"),
    state("MT", "Mato Grosso"),
    state("MS", "Mato Grosso do Sul"),
    state("MG", "Minas Gerais"),
    state("PA", "Pará"),
    state("PB", "Paraíba"),
    state("PR", "Paraná"),
    state("PE", "Pernambuco"),
    state("PI", "Piauí"),
    state("RJ", "Rio de Janeiro"),
    state("RN", "Rio Grande do Norte"),
    state("RS", "Rio Grande do Sul"),
    state("RO", "Rondônia"),
    state("RR", "Roraima"),
    state("SC", "Santa Catarina"),
    state("SP", "São Paulo"),
    state("SE", "Sergipe"),
    state("TO", "Tocantins"),
];

const STATES_MX: &[StateInfo] = &[
    state("DF", "Ciudad de México"),
    state("JA", "Jalisco"),
    state("NL", "Nuevo León"),
    state("AG", "Aguascalientes"),
    state("BC", "Baja California"),
    state("BS", "Baja California Sur"),
    state("CM", "Campeche"),
    state("CS", "Chiapas"),
    state("CH", "Chihuahua"),
    state("CO", "Coahuila"),
    state("CL", "Colima"),
    state("DG", "Durango"),
    state("GT", "Guanajuato"),
    state("GR", "Guerrero"),
    state("HG", "Hidalgo"),
    state("MX", "Estado de México"),
    state("MI", "Michoacán"),
    state("MO", "Morelos"),
    state("NA", "Nayarit"),
    state("OA", "Oaxaca"),
    state("PU", "Puebla"),
    state("QT", "Querétaro"),
    state("QR", "Quintana Roo"),
    state("SL", "San Luis Potosí"),
    state("SI", "Sinaloa"),
    state("SO", "Sonora"),
    state("TB", "Tabasco"),
    state("TM", "Tamaulipas"),
    state("TL", "Tlaxcala"),
    state("VE", "Veracruz"),
    state("YU", "Yucatán"),
    state("ZA", "Zacatecas"),
];

const STATES_JP: &[StateInfo] = &[
    state("JP01", "Hokkaido"),
    state("JP02", "Aomori"),
    state("JP03", "Iwate"),
    state("JP04", "Miyagi"),
    state("JP05", "Akita"),
    state("JP06", "Yamagata"),
    state("JP07", "Fukushima"),
    state("JP08", "Ibaraki"),
    state("JP09", "Tochigi"),
    state("JP10", "Gunma"),
    state("JP11", "Saitama"),
    state("JP12", "Chiba"),
    state("JP13", "Tokyo"),
    state("JP14", "Kanagawa"),
    state("JP15", "Niigata"),
    state("JP16", "Toyama"),
    state("JP17", "Ishikawa"),
    state("JP18", "Fukui"),
    state("JP19", "Yamanashi"),
    state("JP20", "Nagano"),
    state("JP21", "Gifu"),
    state("JP22", "Shizuoka"),
    state("JP23", "Aichi"),
    state("JP24", "Mie"),
    state("JP25", "Shiga"),
    state("JP26", "Kyoto"),
    state("JP27", "Osaka"),
    state("JP28", "Hyogo"),
    state("JP29", "Nara"),
    state("JP30", "Wakayama"),
    state("JP31", "Tottori"),
    state("JP32", "Shimane"),
    state("JP33", "Okayama"),
    state("JP34", "Hiroshima"),
    state("JP35", "Yamaguchi"),
    state("JP36", "Tokushima"),
    state("JP37", "Kagawa"),
    state("JP38", "Ehime"),
    state("JP39", "Kochi"),
    state("JP40", "Fukuoka"),
    state("JP41", "Saga"),
    state("JP42", "Nagasaki"),
    state("JP43", "Kumamoto"),
    state("JP44", "Oita"),
    state("JP45", "Miyazaki"),
    state("JP46", "Kagoshima"),
    state("JP47", "Okinawa"),
];

const STATES_IT: &[StateInfo] = &[
    state("AG", "Agrigento"),
    state("AL", "Alessandria"),
    state("AN", "Ancona"),
    state("AO", "Aosta"),
    state("AR", "Arezzo"),
    state("AP", "Ascoli Piceno"),
    state("AT", "Asti"),
    state("AV", "Avellino"),
    state("BA", "Bari"),
    state("BT", "Barletta-Andria-Trani"),
    state("BL", "Belluno"),
    state("BN", "Benevento"),
    state("BG", "Bergamo"),
    state("BI", "Biella"),
    state("BO", "Bologna"),
    state("BZ", "Bolzano"),
    state("BS", "Brescia"),
    state("BR", "Brindisi"),
    state("CA", "Cagliari"),
    state("CL", "Caltanissetta"),
    state("CB", "Campobasso"),
    state("CE", "Caserta"),
    state("CT", "Catania"),
    state("CZ", "Catanzaro"),
    state("CH", "Chieti"),
    state("CO", "Como"),
    state("CS", "Cosenza"),
    state("CR", "Cremona"),
    state("KR", "Crotone"),
    state("CN", "Cuneo"),
    state("EN", "Enna"),
    state("FM", "Fermo"),
    state("FE", "Ferrara"),
    state("FI", "Firenze"),
    state("FG", "Foggia"),
    state("FC", "Forlì-Cesena"),
    state("FR", "Frosinone"),
    state("GE", "Genova"),
    state("GO", "Gorizia"),
    state("GR", "Grosseto"),
    state("IM", "Imperia"),
    state("IS", "Isernia"),
    state("SP", "La Spezia"),
    state("AQ", "L'Aquila"),
    state("LT", "Latina"),
    state("LE", "Lecce"),
    state("LC", "Lecco"),
    state("LI", "Livorno"),
    state("LO", "Lodi"),
    state("LU", "Lucca"),
    state("MC", "Macerata"),
    state("MN", "Mantova"),
    state("MS", "Massa-Carrara"),
    state("MT", "Matera"),
    state("ME", "Messina"),
    state("MI", "Milano"),
    state("MO", "Modena"),
    state("MB", "Monza e della Brianza"),
    state("NA", "Napoli"),
    state("NO", "Novara"),
    state("NU", "Nuoro"),
    state("OR", "Oristano"),
    state("PD", "Padova"),
    state("PA", "Palermo"),
    state("PR", "Parma"),
    state("PV", "Pavia"),
    state("PG", "Perugia"),
    state("PU", "Pesaro e Urbino"),
    state("PE", "Pescara"),
    state("PC", "Piacenza"),
    state("PI", "Pisa"),
    state("PT", "Pistoia"),
    state("PN", "Pordenone"),
    state("PZ", "Potenza"),
    state("PO", "Prato"),
    state("RG", "Ragusa"),
    state("RA", "Ravenna"),
    state("RC", "Reggio Calabria"),
    state("RE", "Reggio Emilia"),
    state("RI", "Rieti"),
    state("RN", "Rimini"),
    state("RM", "Roma"),
    state("RO", "Rovigo"),
    state("SA", "Salerno"),
    state("SS", "Sassari"),
    state("SV", "Savona"),
    state("SI", "Siena"),
    state("SR", "Siracusa"),
    state("SO", "Sondrio"),
    state("SU", "Sud Sardegna"),
    state("TA", "Taranto"),
    state("TE", "Teramo"),
    state("TR", "Terni"),
    state("TO", "Torino"),
    state("TP", "Trapani"),
    state("TN", "Trento"),
    state("TV", "Treviso"),
    state("TS", "Trieste"),
    state("UD", "Udine"),
    state("VA", "Varese"),
    state("VE", "Venezia"),
    state("VB", "Verbano-Cusio-Ossola"),
    state("VC", "Vercelli"),
    state("VR", "Verona"),
    state("VV", "Vibo Valentia"),
    state("VI", "Vicenza"),
    state("VT", "Viterbo"),
];

const STATES_ES: &[StateInfo] = &[
    state("C", "A Coruña"),
    state("VI", "Araba/Álava"),
    state("AB", "Albacete"),
    state("A", "Alicante"),
    state("AL", "Almería"),
    state("O", "Asturias"),
    state("AV", "Ávila"),
    state("BA", "Badajoz"),
    state("PM", "Baleares"),
    state("B", "Barcelona"),
    state("BU", "Burgos"),
    state("CC", "Cáceres"),
    state("CA", "Cádiz"),
    state("S", "Cantabria"),
    state("CS", "Castellón"),
    state("CE", "Ceuta"),
    state("CR", "Ciudad Real"),
    state("CO", "Córdoba"),
    state("CU", "Cuenca"),
    state("GI", "Girona"),
    state("GR", "Granada"),
    state("GU", "Guadalajara"),
    state("SS", "Gipuzkoa"),
    state("H", "Huelva"),
    state("HU", "Huesca"),
    state("J", "Jaén"),
    state("LO", "La Rioja"),
    state("GC", "Las Palmas"),
    state("LE", "León"),
    state("L", "Lleida"),
    state("LU", "Lugo"),
    state("M", "Madrid"),
    state("MA", "Málaga"),
    state("ML", "Melilla"),
    state("MU", "Murcia"),
    state("NA", "Navarra"),
    state("OR", "Ourense"),
    state("P", "Palencia"),
    state("PO", "Pontevedra"),
    state("SA", "Salamanca"),
    state("TF", "Santa Cruz de Tenerife"),
    state("SG", "Segovia"),
    state("SE", "Sevilla"),
    state("SO", "Soria"),
    state("T", "Tarragona"),
    state("TE", "Teruel"),
    state("TO", "Toledo"),
    state("V", "Valencia"),
    state("VA", "Valladolid"),
    state("BI", "Biscay"),
    state("ZA", "Zamora"),
    state("Z", "Zaragoza"),
];

const STATES_IE: &[StateInfo] = &[
    state("CW", "Carlow"),
    state("CN", "Cavan"),
    state("CE", "Clare"),
    state("CO", "Cork"),
    state("DL", "Donegal"),
    state("D", "Dublin"),
    state("G", "Galway"),
    state("KY", "Kerry"),
    state("KE", "Kildare"),
    state("KK", "Kilkenny"),
    state("LS", "Laois"),
    state("LM", "Leitrim"),
    state("LK", "Limerick"),
    state("LD", "Longford"),
    state("LH", "Louth"),
    state("MO", "Mayo"),
    state("MH", "Meath"),
    state("MN", "Monaghan"),
    state("OY", "Offaly"),
    state("RN", "Roscommon"),
    state("SO", "Sligo"),
    state("TA", "Tipperary"),
    state("WD", "Waterford"),
    state("WH", "Westmeath"),
    state("WX", "Wexford"),
    state("WW", "Wicklow"),
];

const STATES_ZA: &[StateInfo] = &[
    state("EC", "Eastern Cape"),
    state("FS", "Free State"),
    state("GP", "Gauteng"),
    state("KZN", "KwaZulu-Natal"),
    state("LP", "Limpopo"),
    state("MP", "Mpumalanga"),
    state("NC", "Northern Cape"),
    state("NW", "North West"),
    state("WC", "Western Cape"),
];

const STATES_MY: &[StateInfo] = &[
    state("JHR", "Johor"),
    state("KDH", "Kedah"),
    state("KTN", "Kelantan"),
    state("LBN", "Labuan"),
    state("MLK", "Malacca (Melaka)"),
    state("NSN", "Negeri Sembilan"),
    state("PHG", "Pahang"),
    state("PNG", "Penang (Pulau Pinang)"),
    state("PRK", "Perak"),
    state("PLS", "Perlis"),
    state("SBH", "Sabah"),
    state("SWK", "Sarawak"),
    state("SGR", "Selangor"),
    state("TRG", "Terengganu"),
    state("PJY", "Putrajaya"),
    state("KUL", "Kuala Lumpur"),
];

const STATES_ID: &[StateInfo] = &[
    state("AC", "Daerah Istimewa Aceh"),
    state("SU", "Sumatera Utara"),
    state("SB", "Sumatera Barat"),
    state("RI", "Riau"),
    state("KR", "Kepulauan Riau"),
    state("JA", "Jambi"),
    state("SS", "Sumatera Selatan"),
    state("BB", "Bangka Belitung"),
    state("BE", "Bengkulu"),
    state("LA", "Lampung"),
    state("JK", "DKI Jakarta"),
    state("JB", "Jawa Barat"),
    state("JT", "Jawa Tengah"),
    state("JI", "Jawa Timur"),
    state("YO", "Daerah Istimewa Yogyakarta"),
    state("BT", "Banten"),
    state("BA", "Bali"),
    state("NB", "Nusa Tenggara Barat"),
    state("NT", "Nusa Tenggara Timur"),
    state("KB", "Kalimantan Barat"),
    state("KT", "Kalimantan Tengah"),
    state("KI", "Kalimantan Timur"),
    state("KS", "Kalimantan Selatan"),
    state("KU", "Kalimantan Utara"),
    state("SA", "Sulawesi Utara"),
    state("ST", "Sulawesi Tengah"),
    state("SG", "Sulawesi Tenggara"),
    state("SR", "Sulawesi Barat"),
    state("SN", "Sulawesi Selatan"),
    state("GO", "Gorontalo"),
    state("MA", "Maluku"),
    state("MU", "Maluku Utara"),
    state("PA", "Papua"),
    state("PB", "Papua Barat"),
    state("PS", "Papua Selatan"),
    state("PT", "Papua Tengah"),
    state("PE", "Papua Pegunungan"),
    state("PD", "Papua Barat Daya"),
];

const STATES_CN: &[StateInfo] = &[
    state("CN1", "Yunnan / 云南"),
    state("CN2", "Beijing / 北京"),
    state("CN3", "Tianjin / 天津"),
    state("CN4", "Hebei / 河北"),
    state("CN5", "Shanxi / 山西"),
    state("CN6", "Inner Mongolia / 内蒙古"),
    state("CN7", "Liaoning / 辽宁"),
    state("CN8", "Jilin / 吉林"),
    state("CN9", "Heilongjiang / 黑龙江"),
    state("CN10", "Shanghai / 上海"),
    state("CN11", "Jiangsu / 江苏"),
    state("CN12", "Zhejiang / 浙江"),
    state("CN13", "Anhui / 安徽"),
    state("CN14", "Fujian / 福建"),
    state("CN15", "Jiangxi / 江西"),
    state("CN16", "Shandong / 山东"),
    state("CN17", "Henan / 河南"),
    state("CN18", "Hubei / 湖北"),
    state("CN19", "Hunan / 湖南"),
    state("CN20", "Guangdong / 广东"),
    state("CN21", "Guangxi Zhuang / 广西壮族"),
    state("CN22", "Hainan / 海南"),
    state("CN23", "Chongqing / 重庆"),
    state("CN24", "Sichuan / 四川"),
    state("CN25", "Guizhou / 贵州"),
    state("CN26", "Shaanxi / 陕西"),
    state("CN27", "Gansu / 甘肃"),
    state("CN28", "Qinghai / 青海"),
    state("CN29", "Ningxia Hui / 宁夏"),
    state("CN30", "Macao / 澳门"),
    state("CN31", "Tibet / 西藏"),
    state("CN32", "Xinjiang / 新疆"),
    state("CN33", "Hong Kong / 香港"),
    state("CN34", "Taiwan / 台湾"),
];

const STATES_AR: &[StateInfo] = &[
    state("C", "Ciudad Autónoma de Buenos Aires"),
    state("B", "Buenos Aires"),
    state("K", "Catamarca"),
    state("H", "Chaco"),
    state("U", "Chubut"),
    state("X", "Córdoba"),
    state("W", "Corrientes"),
    state("E", "Entre Ríos"),
    state("P", "Formosa"),
    state("Y", "Jujuy"),
    state("L", "La Pampa"),
    state("F", "La Rioja"),
    state("M", "Mendoza"),
    state("N", "Misiones"),
    state("Q", "Neuquén"),
    state("R", "Río Negro"),
    state("A", "Salta"),
    state("J", "San Juan"),
    state("D", "San Luis"),
    state("Z", "Santa Cruz"),
    state("S", "Santa Fe"),
    state("G", "Santiago del Estero"),
    state("V", "Tierra del Fuego"),
    state("T", "Tucumán"),
];

const STATES_CH: &[StateInfo] = &[
    state("AG", "Aargau"),
    state("AR", "Appenzell Ausserrhoden"),
    state("AI", "Appenzell Innerrhoden"),
    state("BL", "Basel-Landschaft"),
    state("BS", "Basel-Stadt"),
    state("BE", "Bern"),
    state("FR", "Fribourg"),
    state("GE", "Geneva"),
    state("GL", "Glarus"),
    state("GR", "Graubünden"),
    state("JU", "Jura"),
    state("LU", "Lucerne"),
    state("NE", "Neuchâtel"),
    state("NW", "Nidwalden"),
    state("OW", "Obwalden"),
    state("SH", "Schaffhausen"),
    state("SZ", "Schwyz"),
    state("SO", "Solothurn"),
    state("SG", "St. Gallen"),
    state("TG", "Thurgau"),
    state("TI", "Ticino"),
    state("UR", "Uri"),
    state("VS", "Valais"),
    state("VD", "Vaud"),
    state("ZG", "Zug"),
    state("ZH", "Zurich"),
];

/// Return all ISO 3166-1 alpha-2 countries sorted alphabetically by name.
pub fn list_countries() -> &'static [CountryInfo] {
    COUNTRIES
}

/// Look up country metadata by ISO 3166-1 alpha-2 code (case-insensitive).
pub fn find_country(code: &str) -> Option<&'static CountryInfo> {
    let norm = code.trim();
    if norm.len() != 2 {
        return None;
    }
    COUNTRIES.iter().find(|c| c.code.eq_ignore_ascii_case(norm))
}

/// Return the display name for a country code, falling back to the uppercase code.
pub fn country_name(code: &str) -> String {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    find_country(trimmed)
        .map(|c| c.name.to_owned())
        .unwrap_or_else(|| trimmed.to_ascii_uppercase())
}

/// Return the known subdivisions (states/provinces/prefectures/cantons/counties)
/// for a country code, or an empty slice if none are defined.
pub fn states_for_country(country_code: &str) -> &'static [StateInfo] {
    match country_code.trim().to_ascii_uppercase().as_str() {
        "US" => STATES_US,
        "CA" => STATES_CA,
        "AU" => STATES_AU,
        "NZ" => STATES_NZ,
        "DE" => STATES_DE,
        "IN" => STATES_IN,
        "BR" => STATES_BR,
        "MX" => STATES_MX,
        "JP" => STATES_JP,
        "IT" => STATES_IT,
        "ES" => STATES_ES,
        "IE" => STATES_IE,
        "ZA" => STATES_ZA,
        "MY" => STATES_MY,
        "ID" => STATES_ID,
        "CN" => STATES_CN,
        "AR" => STATES_AR,
        "CH" => STATES_CH,
        _ => &[],
    }
}

/// Resolve a subdivision name from a country code and state code (case-insensitive).
pub fn state_name(country_code: &str, state_code: &str) -> Option<&'static str> {
    let target = state_code.trim();
    if target.is_empty() {
        return None;
    }
    states_for_country(country_code)
        .iter()
        .find(|s| s.code.eq_ignore_ascii_case(target))
        .map(|s| s.name)
}

fn is_n_digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_us_zip(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() == 5 {
        return b.iter().all(u8::is_ascii_digit);
    }
    if b.len() == 10 && (b[5] == b'-' || b[5] == b' ') {
        return b[..5].iter().all(u8::is_ascii_digit) && b[6..].iter().all(u8::is_ascii_digit);
    }
    false
}

fn is_ca_postcode(s: &str) -> bool {
    let compact: Vec<u8> = s
        .bytes()
        .filter(|&b| b != b' ' && b != b'-')
        .map(|b| b.to_ascii_uppercase())
        .collect();
    if compact.len() != 6 {
        return false;
    }
    let valid_letter =
        |b: u8| b.is_ascii_uppercase() && !matches!(b, b'D' | b'F' | b'I' | b'O' | b'Q' | b'U');
    valid_letter(compact[0])
        && !matches!(compact[0], b'W' | b'Z')
        && compact[1].is_ascii_digit()
        && valid_letter(compact[2])
        && compact[3].is_ascii_digit()
        && valid_letter(compact[4])
        && compact[5].is_ascii_digit()
}

fn is_gb_postcode(s: &str) -> bool {
    let compact: Vec<u8> = s
        .bytes()
        .filter(|&b| b != b' ' && b != b'-')
        .map(|b| b.to_ascii_uppercase())
        .collect();
    if !(5..=7).contains(&compact.len()) {
        return false;
    }
    if compact.as_slice() == b"GIR0AA" {
        return true;
    }
    let (outward, inward) = compact.split_at(compact.len() - 3);
    if !(inward[0].is_ascii_digit()
        && inward[1].is_ascii_uppercase()
        && inward[2].is_ascii_uppercase())
    {
        return false;
    }
    match outward {
        [a, d] => a.is_ascii_uppercase() && d.is_ascii_digit(),
        [a, b, c] => {
            a.is_ascii_uppercase()
                && ((b.is_ascii_digit() && (c.is_ascii_digit() || c.is_ascii_uppercase()))
                    || (b.is_ascii_uppercase() && c.is_ascii_digit()))
        }
        [a, b, c, d] => {
            a.is_ascii_uppercase()
                && b.is_ascii_uppercase()
                && c.is_ascii_digit()
                && (d.is_ascii_digit() || d.is_ascii_uppercase())
        }
        _ => false,
    }
}

fn is_nl_postcode(s: &str) -> bool {
    let compact: Vec<u8> = s
        .bytes()
        .filter(|&b| b != b' ' && b != b'-')
        .map(|b| b.to_ascii_uppercase())
        .collect();
    compact.len() == 6
        && compact[0] != b'0'
        && compact[..4].iter().all(u8::is_ascii_digit)
        && compact[4].is_ascii_uppercase()
        && compact[5].is_ascii_uppercase()
}

fn is_jp_postcode(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() == 7 {
        return b.iter().all(u8::is_ascii_digit);
    }
    if b.len() == 8 && (b[3] == b'-' || b[3] == b' ') {
        return b[..3].iter().all(u8::is_ascii_digit) && b[4..].iter().all(u8::is_ascii_digit);
    }
    false
}

fn is_br_postcode(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() == 8 {
        return b.iter().all(u8::is_ascii_digit);
    }
    if b.len() == 9 && (b[5] == b'-' || b[5] == b' ') {
        return b[..5].iter().all(u8::is_ascii_digit) && b[6..].iter().all(u8::is_ascii_digit);
    }
    false
}

fn is_digits_with_sep(s: &str, left: usize, right: usize, sep_chars: &[u8]) -> bool {
    let b = s.as_bytes();
    if b.len() == left + right {
        return b.iter().all(u8::is_ascii_digit);
    }
    if b.len() == left + 1 + right && sep_chars.contains(&b[left]) {
        return b[..left].iter().all(u8::is_ascii_digit)
            && b[left + 1..].iter().all(u8::is_ascii_digit);
    }
    false
}

fn is_ie_eircode(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    let compact: Vec<u8> = s
        .bytes()
        .filter(|&b| b != b' ' && b != b'-')
        .map(|b| b.to_ascii_uppercase())
        .collect();
    if compact.len() != 7 {
        return false;
    }
    let routing_ok = compact[0].is_ascii_uppercase()
        && compact[1].is_ascii_digit()
        && (compact[2].is_ascii_digit()
            || (compact[0] == b'D' && compact[1] == b'6' && compact[2] == b'W'));
    routing_ok && compact[3..].iter().all(u8::is_ascii_alphanumeric)
}

fn is_ar_postcode(s: &str) -> bool {
    if is_n_digits(s, 4) {
        return true;
    }
    let b = s.as_bytes();
    b.len() == 8
        && b[0].is_ascii_alphabetic()
        && b[1..5].iter().all(u8::is_ascii_digit)
        && b[5..8].iter().all(u8::is_ascii_alphabetic)
}

/// Validate a postal/ZIP code according to WooCommerce country-specific rules.
pub fn validate_postcode(country_code: &str, postcode: &str) -> bool {
    let cc = country_code.trim().to_ascii_uppercase();
    let pc = postcode.trim();

    // Countries/territories that do not use postal codes (always valid).
    if matches!(
        cc.as_str(),
        "AE" | "AG"
            | "AO"
            | "AW"
            | "BF"
            | "BI"
            | "BJ"
            | "BO"
            | "BQ"
            | "BS"
            | "BW"
            | "BZ"
            | "CD"
            | "CF"
            | "CG"
            | "CI"
            | "CK"
            | "CM"
            | "CW"
            | "DJ"
            | "DM"
            | "ER"
            | "FJ"
            | "GA"
            | "GD"
            | "GH"
            | "GM"
            | "GQ"
            | "GY"
            | "HK"
            | "JM"
            | "KI"
            | "KM"
            | "KN"
            | "LY"
            | "ML"
            | "MO"
            | "MR"
            | "MW"
            | "NA"
            | "NR"
            | "NU"
            | "PA"
            | "QA"
            | "RW"
            | "SB"
            | "SC"
            | "SL"
            | "SR"
            | "ST"
            | "SX"
            | "SY"
            | "TD"
            | "TG"
            | "TK"
            | "TL"
            | "TO"
            | "TV"
            | "TZ"
            | "UG"
            | "VU"
            | "WS"
            | "YE"
            | "ZW"
    ) {
        return true;
    }

    // Ireland: Eircode is optional; validate structure when supplied.
    if cc == "IE" {
        return is_ie_eircode(pc);
    }

    if pc.is_empty() {
        return false;
    }

    match cc.as_str() {
        "US" | "PR" | "AS" | "GU" | "MP" | "VI" | "UM" | "FM" | "MH" | "PW" => is_us_zip(pc),
        "CA" => is_ca_postcode(pc),
        "GB" | "UK" | "GG" | "JE" | "IM" => is_gb_postcode(pc),
        "NL" => is_nl_postcode(pc),
        "JP" => is_jp_postcode(pc),
        "BR" => is_br_postcode(pc),
        "AR" => is_ar_postcode(pc),
        "AU" | "NZ" | "DK" | "NO" | "CH" | "AT" | "BE" | "ZA" | "HU" | "SI" | "LU" | "LI"
        | "BG" | "CY" | "PH" | "BD" | "TN" | "VE" | "GE" | "MK" | "MD" | "AM" => is_n_digits(pc, 4),
        "DE" | "FR" | "IT" | "ES" | "MY" | "ID" | "FI" | "TH" | "TR" | "MX" | "KR" | "EG"
        | "SA" | "HR" | "EE" | "UA" | "PK" | "PE" | "DZ" | "MA" | "RS" | "BA" | "ME" | "DO"
        | "CR" | "GT" | "HN" | "NI" | "LK" | "JO" | "KW" | "IQ" | "NP" | "UY" | "PY" => {
            is_n_digits(pc, 5)
        }
        "SE" | "CZ" | "SK" | "GR" => is_digits_with_sep(pc, 3, 2, b" "),
        "PL" => is_digits_with_sep(pc, 2, 3, b"-"),
        "PT" => is_digits_with_sep(pc, 4, 3, b"-") || is_n_digits(pc, 4),
        "IN" => is_digits_with_sep(pc, 3, 3, b" "),
        "SG" | "CN" | "RU" | "BY" | "KZ" | "RO" | "CO" | "EC" | "NG" | "VN" | "UZ" | "KG"
        | "TJ" | "TM" | "TT" => is_n_digits(pc, 6),
        "TW" => is_n_digits(pc, 3) || is_n_digits(pc, 5) || is_n_digits(pc, 6),
        "IL" => is_n_digits(pc, 5) || is_n_digits(pc, 7),
        "CL" => is_digits_with_sep(pc, 3, 4, b"-"),
        "IS" | "FO" | "OM" | "PG" | "MG" | "LS" | "BH" => is_n_digits(pc, 3) || is_n_digits(pc, 4),
        "LV" => {
            let stripped = pc
                .strip_prefix("LV-")
                .or_else(|| pc.strip_prefix("lv-"))
                .unwrap_or(pc);
            is_n_digits(stripped, 4)
        }
        "LT" => {
            let stripped = pc
                .strip_prefix("LT-")
                .or_else(|| pc.strip_prefix("lt-"))
                .unwrap_or(pc);
            is_n_digits(stripped, 5)
        }
        "MT" => {
            let compact: Vec<u8> = pc
                .bytes()
                .filter(|&b| b != b' ' && b != b'-')
                .map(|b| b.to_ascii_uppercase())
                .collect();
            compact.len() == 7
                && compact[..3].iter().all(u8::is_ascii_uppercase)
                && compact[3..].iter().all(u8::is_ascii_digit)
        }
        _ => {
            (2..=12).contains(&pc.len())
                && pc
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b' ' || b == b'-')
        }
    }
}

fn push_non_empty(lines: &mut Vec<String>, line: String) {
    let trimmed = line.trim();
    if !trimmed.is_empty() {
        lines.push(trimmed.to_owned());
    }
}

fn join_space(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Format an address according to country-specific postal conventions.
pub fn format_address(addr: &Address) -> String {
    let cc = addr.country.trim().to_ascii_uppercase();
    let full_name = addr.full_name();
    let company = addr.company.trim();
    let addr1 = addr.address_1.trim();
    let addr2 = addr.address_2.trim();
    let city = addr.city.trim();
    let state_raw = addr.state.trim();
    let state_display = state_name(&cc, state_raw)
        .filter(|_| matches!(cc.as_str(), "JP" | "CN" | "KR" | "TW" | "IE"))
        .unwrap_or(state_raw);
    let postcode = addr.postcode.trim();
    let country_display = country_name(&cc);

    let mut lines: Vec<String> = Vec::new();

    match cc.as_str() {
        // East Asian top-down order: Postcode, State City Street, Company, Name, Country
        "JP" | "CN" | "KR" | "TW" => {
            push_non_empty(&mut lines, postcode.to_owned());
            push_non_empty(&mut lines, join_space(&[state_display, city, addr1]));
            push_non_empty(&mut lines, addr2.to_owned());
            push_non_empty(&mut lines, company.to_owned());
            push_non_empty(&mut lines, full_name);
            push_non_empty(&mut lines, country_display);
        }
        // UK / Ireland: City, optional County/State, Postcode on separate lines
        "GB" | "UK" | "IE" | "GG" | "JE" | "IM" => {
            push_non_empty(&mut lines, full_name);
            push_non_empty(&mut lines, company.to_owned());
            push_non_empty(&mut lines, addr1.to_owned());
            push_non_empty(&mut lines, addr2.to_owned());
            push_non_empty(&mut lines, city.to_owned());
            push_non_empty(&mut lines, state_display.to_owned());
            push_non_empty(&mut lines, postcode.to_owned());
            push_non_empty(&mut lines, country_display);
        }
        // Continental Europe & Latin America postcode-first style: `{postcode} {city}`
        "DE" | "FR" | "NL" | "IT" | "ES" | "AT" | "CH" | "BE" | "DK" | "NO" | "SE" | "FI"
        | "PL" | "CZ" | "SK" | "PT" | "GR" | "RO" | "HU" | "SI" | "HR" | "BG" | "LU" | "LI"
        | "EE" | "LV" | "LT" | "IS" | "TR" | "RU" | "UA" | "AR" | "CL" | "UY" => {
            push_non_empty(&mut lines, full_name);
            push_non_empty(&mut lines, company.to_owned());
            push_non_empty(&mut lines, addr1.to_owned());
            push_non_empty(&mut lines, addr2.to_owned());
            let pc_city = join_space(&[postcode, city]);
            if matches!(cc.as_str(), "IT" | "ES" | "AR") && !state_display.is_empty() {
                push_non_empty(&mut lines, join_space(&[&pc_city, state_display]));
            } else {
                push_non_empty(&mut lines, pc_city);
            }
            push_non_empty(&mut lines, country_display);
        }
        // US / CA / AU / NZ / default: `{city}, {state} {postcode}`
        _ => {
            push_non_empty(&mut lines, full_name);
            push_non_empty(&mut lines, company.to_owned());
            push_non_empty(&mut lines, addr1.to_owned());
            push_non_empty(&mut lines, addr2.to_owned());
            let state_pc = join_space(&[state_display, postcode]);
            let city_line = match (city.is_empty(), state_pc.is_empty()) {
                (false, false) => format!("{city}, {state_pc}"),
                (false, true) => city.to_owned(),
                (true, false) => state_pc,
                (true, true) => String::new(),
            };
            push_non_empty(&mut lines, city_line);
            push_non_empty(&mut lines, country_display);
        }
    }

    lines.join("\n")
}

/// Serialize a `CountryInfo` into WooCommerce `/wc/v3/data/countries` JSON format.
pub fn country_to_wc_json(c: &CountryInfo) -> JsonValue {
    let states: Vec<JsonValue> = states_for_country(c.code)
        .iter()
        .map(|s| json!({ "code": s.code, "name": s.name }))
        .collect();
    json!({
        "code": c.code,
        "name": c.name,
        "states": states,
    })
}

/// Serialize all 7 continents with nested country metadata in WooCommerce `/wc/v3/data/continents` JSON format.
pub fn list_continents_wc_json() -> JsonValue {
    let continents: Vec<JsonValue> = CONTINENTS
        .iter()
        .map(|&(cont_code, cont_name)| {
            let countries: Vec<JsonValue> = COUNTRIES
                .iter()
                .filter(|c| c.continent == cont_code)
                .map(|c| {
                    let states: Vec<JsonValue> = states_for_country(c.code)
                        .iter()
                        .map(|s| json!({ "code": s.code, "name": s.name }))
                        .collect();
                    json!({
                        "code": c.code,
                        "name": c.name,
                        "currency_code": c.currency,
                        "states": states,
                    })
                })
                .collect();
            json!({
                "code": cont_code,
                "name": cont_name,
                "countries": countries,
            })
        })
        .collect();
    JsonValue::Array(continents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn countries_catalog_is_complete_unique_and_sorted() {
        let countries = list_countries();
        assert_eq!(countries.len(), 249);
        let mut codes = HashSet::new();
        for c in countries {
            assert_eq!(c.code.len(), 2);
            assert!(codes.insert(c.code), "duplicate country code {}", c.code);
            assert!(!c.name.is_empty());
            assert!(!c.currency.is_empty());
            assert!(!c.postcode_label.is_empty());
        }
        assert_eq!(find_country("us").unwrap().currency, "USD");
        assert_eq!(find_country("IE").unwrap().postcode_label, "Eircode");
        assert_eq!(find_country("IN").unwrap().postcode_label, "PIN");
        assert_eq!(country_name("gb"), "United Kingdom (UK)");
    }

    #[test]
    fn states_lists_cover_major_countries() {
        assert!(states_for_country("US").len() >= 51);
        assert_eq!(states_for_country("CA").len(), 13);
        assert_eq!(states_for_country("AU").len(), 8);
        assert_eq!(states_for_country("NZ").len(), 16);
        assert_eq!(states_for_country("DE").len(), 16);
        assert_eq!(states_for_country("IN").len(), 36);
        assert_eq!(states_for_country("BR").len(), 27);
        assert_eq!(states_for_country("MX").len(), 32);
        assert_eq!(states_for_country("JP").len(), 47);
        assert!(states_for_country("IT").len() >= 20);
        assert!(states_for_country("ES").len() >= 50);
        assert_eq!(states_for_country("IE").len(), 26);
        assert_eq!(states_for_country("ZA").len(), 9);
        assert_eq!(states_for_country("MY").len(), 16);
        assert!(states_for_country("ID").len() >= 34);
        assert_eq!(states_for_country("CN").len(), 34);
        assert_eq!(states_for_country("AR").len(), 24);
        assert_eq!(states_for_country("CH").len(), 26);

        assert_eq!(state_name("US", "ca"), Some("California"));
        assert_eq!(state_name("AU", "NSW"), Some("New South Wales"));
        assert_eq!(state_name("JP", "JP13"), Some("Tokyo"));
        assert_eq!(state_name("CH", "ZH"), Some("Zurich"));
    }

    #[test]
    fn postcode_validation_matches_country_rules() {
        assert!(validate_postcode("US", "94107"));
        assert!(validate_postcode("US", "94107-1234"));
        assert!(!validate_postcode("US", "9410"));
        assert!(validate_postcode("CA", "M5V 3L9"));
        assert!(validate_postcode("CA", "K1A0B1"));
        assert!(!validate_postcode("CA", "12345"));
        assert!(validate_postcode("GB", "SW1A 1AA"));
        assert!(validate_postcode("GB", "EC1A 1BB"));
        assert!(!validate_postcode("GB", "12345"));
        assert!(validate_postcode("AU", "2000"));
        assert!(validate_postcode("DE", "10115"));
        assert!(validate_postcode("JP", "100-0001"));
        assert!(validate_postcode("NL", "1012 AB"));
        assert!(validate_postcode("BR", "01310-100"));
        assert!(validate_postcode("IN", "110001"));
        assert!(validate_postcode("IE", ""));
        assert!(validate_postcode("IE", "D02 X285"));
        assert!(validate_postcode("AE", ""));
        assert!(validate_postcode("HK", ""));
    }

    #[test]
    fn address_formatting_honors_country_conventions() {
        let us = Address {
            first_name: "Ada".into(),
            last_name: "Lovelace".into(),
            address_1: "1 Main St".into(),
            city: "San Francisco".into(),
            state: "CA".into(),
            postcode: "94107".into(),
            country: "US".into(),
            ..Default::default()
        };
        assert_eq!(
            format_address(&us),
            "Ada Lovelace\n1 Main St\nSan Francisco, CA 94107\nUnited States (US)"
        );

        let de = Address {
            first_name: "Max".into(),
            last_name: "Mustermann".into(),
            address_1: "Unter den Linden 1".into(),
            city: "Berlin".into(),
            postcode: "10117".into(),
            country: "DE".into(),
            ..Default::default()
        };
        assert_eq!(
            format_address(&de),
            "Max Mustermann\nUnter den Linden 1\n10117 Berlin\nGermany"
        );

        let gb = Address {
            first_name: "Alan".into(),
            last_name: "Turing".into(),
            address_1: "10 Downing St".into(),
            city: "London".into(),
            postcode: "SW1A 2AA".into(),
            country: "GB".into(),
            ..Default::default()
        };
        assert_eq!(
            format_address(&gb),
            "Alan Turing\n10 Downing St\nLondon\nSW1A 2AA\nUnited Kingdom (UK)"
        );

        let jp = Address {
            first_name: "Taro".into(),
            last_name: "Yamada".into(),
            address_1: "1-1 Chiyoda".into(),
            city: "Chiyoda-ku".into(),
            state: "JP13".into(),
            postcode: "100-0001".into(),
            country: "JP".into(),
            ..Default::default()
        };
        assert_eq!(
            format_address(&jp),
            "100-0001\nTokyo Chiyoda-ku 1-1 Chiyoda\nTaro Yamada\nJapan"
        );
    }

    #[test]
    fn wc_json_exports_countries_and_continents() {
        let us = find_country("US").unwrap();
        let j = country_to_wc_json(us);
        assert_eq!(j["code"], "US");
        assert!(j["states"].as_array().unwrap().len() >= 50);

        let conts = list_continents_wc_json();
        let arr = conts.as_array().unwrap();
        assert_eq!(arr.len(), 7);
        let total_countries: usize = arr
            .iter()
            .map(|c| c["countries"].as_array().unwrap().len())
            .sum();
        assert_eq!(total_countries, 249);
    }
}
