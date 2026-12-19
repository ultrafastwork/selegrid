//! The Formulas tab's function library: Excel's categories, with the
//! functions the engine calculates (a test checks each against it).

/// A category's button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Financial,
    Logical,
    Text,
    DateTime,
    Lookup,
    Math,
    Statistical,
    Engineering,
    Information,
    Compatibility,
    Web,
}

impl Category {
    /// The categories under More Functions: name and key tip.
    pub const MORE: [(Category, &'static str, char); 5] = [
        (Category::Statistical, "Statistical", 'S'),
        (Category::Engineering, "Engineering", 'E'),
        (Category::Information, "Information", 'I'),
        (Category::Compatibility, "Compatibility", 'C'),
        (Category::Web, "Web", 'W'),
    ];

    /// Its functions, in Excel's alphabetical order.
    pub fn names(self) -> Vec<&'static str> {
        let list = match self {
            Category::Financial => FINANCIAL,
            Category::Logical => LOGICAL,
            Category::Text => TEXT,
            Category::DateTime => DATE_TIME,
            Category::Lookup => LOOKUP,
            Category::Math => MATH,
            Category::Statistical => STATISTICAL,
            Category::Engineering => ENGINEERING,
            Category::Information => INFORMATION,
            Category::Compatibility => COMPATIBILITY,
            Category::Web => WEB,
        };
        list.split_whitespace().collect()
    }
}

const FINANCIAL: &str = "ACCRINT ACCRINTM AMORDEGRC AMORLINC COUPDAYBS COUPDAYS COUPDAYSNC COUPNCD \
    COUPNUM COUPPCD CUMIPMT CUMPRINC DB DDB DISC DOLLARDE DOLLARFR DURATION EFFECT FV FVSCHEDULE \
    INTRATE IPMT IRR ISPMT MDURATION MIRR NOMINAL NPER NPV ODDFPRICE ODDFYIELD ODDLPRICE ODDLYIELD \
    PDURATION PMT PPMT PRICE PRICEDISC PRICEMAT PV RATE RECEIVED RRI SLN SYD TBILLEQ TBILLPRICE \
    TBILLYIELD VDB XIRR XNPV YIELD YIELDDISC YIELDMAT";

const LOGICAL: &str = "AND BYCOL BYROW FALSE IF IFERROR IFNA IFS LAMBDA LET MAKEARRAY MAP NOT OR \
    REDUCE SCAN SWITCH TRUE XOR";

const TEXT: &str = "ARRAYTOTEXT ASC CHAR CLEAN CODE CONCAT DOLLAR EXACT FIND FIXED LEFT LEN LOWER \
    MID NUMBERVALUE PROPER REGEXEXTRACT REGEXREPLACE REGEXTEST REPLACE REPT RIGHT SEARCH SUBSTITUTE \
    T TEXT TEXTAFTER TEXTBEFORE TEXTJOIN TEXTSPLIT TRIM UNICHAR UNICODE UPPER VALUE VALUETOTEXT";

const DATE_TIME: &str = "DATE DATEDIF DATEVALUE DAY DAYS DAYS360 EDATE EOMONTH HOUR ISOWEEKNUM \
    MINUTE MONTH NETWORKDAYS NETWORKDAYS.INTL NOW SECOND TIME TIMEVALUE TODAY WEEKDAY WEEKNUM \
    WORKDAY WORKDAY.INTL YEAR YEARFRAC";

const LOOKUP: &str = "ADDRESS AREAS CHOOSE CHOOSECOLS CHOOSEROWS COLUMN COLUMNS DROP EXPAND FILTER \
    FORMULATEXT HLOOKUP HSTACK HYPERLINK INDEX INDIRECT LOOKUP MATCH OFFSET ROW ROWS SORT SORTBY \
    TAKE TOCOL TOROW TRANSPOSE TRIMRANGE UNIQUE VLOOKUP VSTACK WRAPCOLS WRAPROWS XLOOKUP XMATCH";

const MATH: &str = "ABS ACOS ACOSH ACOT ACOTH ARABIC ASIN ASINH ATAN ATAN2 ATANH BASE CEILING.MATH \
    COMBIN COMBINA COS COSH COT COTH CSC CSCH DECIMAL DEGREES EVEN EXP FACT FACTDOUBLE FLOOR.MATH \
    GCD INT LCM LN LOG LOG10 MDETERM MINVERSE MMULT MOD MROUND MULTINOMIAL MUNIT ODD PERCENTOF PI \
    POWER PRODUCT QUOTIENT RADIANS RAND RANDARRAY RANDBETWEEN ROMAN ROUND ROUNDDOWN ROUNDUP SEC \
    SECH SEQUENCE SERIESSUM SIGN SIN SINH SQRT SQRTPI SUBTOTAL SUM SUMIF SUMIFS SUMPRODUCT SUMSQ \
    SUMX2MY2 SUMX2PY2 SUMXMY2 TAN TANH TRUNC";

const STATISTICAL: &str = "AVEDEV AVERAGE AVERAGEA AVERAGEIF AVERAGEIFS BETA.DIST BETA.INV BINOM.DIST \
    BINOM.DIST.RANGE BINOM.INV CHISQ.DIST CHISQ.DIST.RT CHISQ.INV CHISQ.INV.RT CHISQ.TEST \
    CONFIDENCE.NORM CONFIDENCE.T CORREL COUNT COUNTA COUNTBLANK COUNTIF COUNTIFS COVARIANCE.P \
    COVARIANCE.S DEVSQ EXPON.DIST F.DIST F.DIST.RT F.INV F.INV.RT F.TEST FISHER FISHERINV \
    FORECAST.ETS FORECAST.ETS.CONFINT FORECAST.ETS.SEASONALITY FORECAST.ETS.STAT FORECAST.LINEAR \
    FREQUENCY GAMMA GAMMA.DIST GAMMA.INV GAMMALN GAMMALN.PRECISE GAUSS GEOMEAN GROWTH HARMEAN \
    HYPGEOM.DIST INTERCEPT KURT LARGE LINEST LOGEST LOGNORM.DIST LOGNORM.INV MAX MAXA MAXIFS \
    MEDIAN MIN MINA MINIFS MODE.MULT MODE.SNGL NEGBINOM.DIST NORM.DIST NORM.INV NORM.S.DIST \
    NORM.S.INV PEARSON PERCENTILE.EXC PERCENTILE.INC PERCENTRANK.EXC PERCENTRANK.INC PERMUT \
    PERMUTATIONA PHI POISSON.DIST PROB QUARTILE.EXC QUARTILE.INC RANK.AVG RANK.EQ RSQ SKEW SKEW.P \
    SLOPE SMALL STANDARDIZE STDEV.P STDEV.S STDEVA STDEVPA STEYX T.DIST T.DIST.2T T.DIST.RT T.INV \
    T.INV.2T T.TEST TREND TRIMMEAN VAR.P VAR.S VARA VARPA WEIBULL.DIST Z.TEST";

const ENGINEERING: &str = "BESSELI BESSELJ BESSELK BESSELY BIN2DEC BIN2HEX BIN2OCT BITAND BITLSHIFT \
    BITOR BITRSHIFT BITXOR COMPLEX CONVERT DEC2BIN DEC2HEX DEC2OCT DELTA ERF ERF.PRECISE ERFC \
    ERFC.PRECISE GESTEP HEX2BIN HEX2DEC HEX2OCT IMABS IMAGINARY IMARGUMENT IMCONJUGATE IMCOS IMCOSH \
    IMCOT IMCSC IMCSCH IMDIV IMEXP IMLN IMLOG10 IMLOG2 IMPOWER IMPRODUCT IMREAL IMSEC IMSECH IMSIN \
    IMSINH IMSQRT IMSUB IMSUM IMTAN OCT2BIN OCT2DEC OCT2HEX";

const INFORMATION: &str = "CELL ERROR.TYPE INFO ISBLANK ISERR ISERROR ISEVEN ISFORMULA ISLOGICAL \
    ISNA ISNONTEXT ISNUMBER ISODD ISOMITTED ISREF ISTEXT N NA SHEET SHEETS TYPE";

const COMPATIBILITY: &str = "BETADIST BETAINV BINOMDIST CEILING CHIDIST CHIINV CHITEST CONCATENATE \
    CONFIDENCE COVAR CRITBINOM EXPONDIST FDIST FINV FLOOR FORECAST FTEST GAMMADIST GAMMAINV \
    HYPGEOMDIST LOGINV LOGNORMDIST MODE NEGBINOMDIST NORMDIST NORMINV NORMSDIST NORMSINV PERCENTILE \
    PERCENTRANK POISSON QUARTILE RANK STDEV STDEVP TDIST TINV TTEST VAR VARP WEIBULL ZTEST";

const WEB: &str = "ENCODEURL";

#[cfg(test)]
mod tests {
    use super::*;
    use fs_calc::{Engine, IronCalcEngine};

    #[test]
    fn the_engine_knows_every_function() {
        let mut engine = match IronCalcEngine::new_empty() {
            Ok(e) => e,
            Err(err) => panic!("{err}"),
        };
        let all = [
            Category::Financial,
            Category::Logical,
            Category::Text,
            Category::DateTime,
            Category::Lookup,
            Category::Math,
            Category::Statistical,
            Category::Engineering,
            Category::Information,
            Category::Compatibility,
            Category::Web,
        ];
        let mut row = 0;
        let mut names = Vec::new();
        for category in all {
            let list = category.names();
            let mut sorted = list.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(list, sorted, "{category:?} is in order, once each");
            names.extend(list);
        }
        for name in &names {
            row += 1;
            assert_eq!(
                engine.set_input(0, row, 1, &format!("={name}(1)")),
                Ok(()),
                "{name}"
            );
        }
        engine.evaluate();
        let unknown: Vec<&str> = (1..=row)
            .filter(|&r| engine.display_value(0, r, 1).as_deref() == Ok("#NAME?"))
            .map(|r| names[r as usize - 1])
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }
}
