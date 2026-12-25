//! QMF-based Spectral Band Replication (profile 5), inspired by mp3PRO SBR.
//!
//! The core codec runs at half the output sample rate. This module analyzes
//! the decoded core with a 32-band complex QMF, patches the high QMF bands
//! from low bands using transmitted envelopes/noise/phase cues, and synthesizes
//! full-rate PCM with a 64-band complex QMF.
//!
//! The QMF prototype window and transform structure follow the MIT-licensed
//! `tems-mp3` mp3PRO implementation (`src/sbr/qmf.rs`, `src/sbr/tables.rs`),
//! Copyright the tems-mp3 authors.

use std::f32::consts::PI;
use std::sync::OnceLock;

pub const QMF_PROTO: [f32; 640] = [
    -0.0005525286542251706,
    -0.0005617692368105054,
    -0.0004947517882101238,
    -0.0004875228041782975,
    -0.0004893791046924889,
    -0.000504071416798979,
    -0.0005226564244367182,
    -0.0005466565489768982,
    -0.0005677802837453783,
    -0.0005870930617675185,
    -0.0006132747512310743,
    -0.000631249335128814,
    -0.0006540333270095289,
    -0.0006777690723538399,
    -0.0006941614556126297,
    -0.0007157736690714955,
    -0.0007255043019540608,
    -0.0007440941990353167,
    -0.0007490597781725228,
    -0.000768137164413929,
    -0.0007724848692305386,
    -0.0007834332063794136,
    -0.0007779869483783841,
    -0.0007803664775565267,
    -0.00078014493919909,
    -0.0007757977582514286,
    -0.000763079384341836,
    -0.00075300014577806,
    -0.0007319357246160507,
    -0.0007215391960926354,
    -0.0006917937425896525,
    -0.0006650415016338229,
    -0.0006341594853438437,
    -0.0005946119199506938,
    -0.0005564576131291687,
    -0.0005145572358742356,
    -0.00046063255285844207,
    -0.0004095121403224766,
    -0.00035011759609915316,
    -0.00028969813138246536,
    -0.00020983372814953327,
    -0.00014463809202425182,
    -6.17334371781908e-05,
    1.3494974155037198e-05,
    0.00010943831148324534,
    0.00020430170116014779,
    0.0002949531190097332,
    0.0004026540264021605,
    0.0005107388715259731,
    0.0006239376380108297,
    0.000745802593883127,
    0.0008608443313278258,
    0.0009885987965390086,
    0.001125015551224351,
    0.0012577885063365102,
    0.0013902494683861732,
    0.0015443220036104321,
    0.0016868083039298654,
    0.0018348265439271927,
    0.001984114060178399,
    0.002146158367395401,
    0.002301725558936596,
    0.002462561707943678,
    0.0026201759465038776,
    0.002787046367302537,
    0.002946944674476981,
    0.003112541977316141,
    0.003273961367085576,
    0.003441887442022562,
    0.003600826719775796,
    0.0037603923119604588,
    0.003920743241906166,
    0.00408197520300746,
    0.004226427059620619,
    0.0043730721808969975,
    0.004520985297858715,
    0.004660645965486765,
    0.004793256055563688,
    0.004913760349154472,
    0.0050393021665513515,
    0.005140735302120447,
    0.005246116779744625,
    0.005347168073058128,
    0.005419677589088678,
    0.005487604066729546,
    0.005547571461647749,
    0.005593802314251661,
    0.005622064229100943,
    0.0056455195881426334,
    0.005638919770717621,
    0.005626611411571503,
    0.0055917128920555115,
    0.00554043659940362,
    0.005475378129631281,
    0.005383897572755814,
    0.005271575879305601,
    0.005138227716088295,
    0.0049839685671031475,
    0.004810946993529797,
    0.00460395310074091,
    0.004380186088383198,
    0.004125164356082678,
    0.0038456409238278866,
    0.0035401247441768646,
    0.0032091885805130005,
    0.002844675676897168,
    0.0024508540518581867,
    0.0020274175330996513,
    0.0015784682473167777,
    0.0010902328649535775,
    0.0005832264432683587,
    2.7604519345914014e-05,
    -0.0005464280839078128,
    -0.0011568135814741254,
    -0.0018039472633972764,
    -0.002482672454789281,
    -0.003193377749994397,
    -0.0039401124231517315,
    -0.004722259473055601,
    -0.005533721297979355,
    -0.006379229482263327,
    -0.007261581718921661,
    -0.008179822936654091,
    -0.009132533334195614,
    -0.010115021839737892,
    -0.01113155484199524,
    -0.012184999883174896,
    -0.013271821662783623,
    0.01439046673476696,
    0.015540555119514465,
    0.0167324710637331,
    0.017943337559700012,
    0.019187243655323982,
    0.020453179255127907,
    0.02174675464630127,
    0.0230680163949728,
    0.02441609837114811,
    0.025787584483623505,
    0.027185942977666855,
    0.028607217594981194,
    0.030050266534090042,
    0.03150176256895065,
    0.03297540917992592,
    0.0344620943069458,
    0.03596975654363632,
    0.03748128563165665,
    0.03900536894798279,
    0.04053491726517677,
    0.042064908891916275,
    0.043609753251075745,
    0.04514884203672409,
    0.046684302389621735,
    0.0482165701687336,
    0.049738574773073196,
    0.051255617290735245,
    0.05276307463645935,
    0.05424527823925018,
    0.05571736395359039,
    0.05716164410114288,
    0.0585915669798851,
    0.0599837489426136,
    0.06134551763534546,
    0.0626857802271843,
    0.06397158652544022,
    0.06522470712661743,
    0.0664367526769638,
    0.06760759651660919,
    0.06870438158512115,
    0.06976302713155746,
    0.07076287269592285,
    0.07170026749372482,
    0.07256826013326645,
    0.07336202263832092,
    0.07410036772489548,
    0.07474525272846222,
    0.07531373202800751,
    0.0758008360862732,
    0.0761992484331131,
    0.07649921625852585,
    0.07670935243368149,
    0.07681740075349808,
    0.07682300359010696,
    0.07672049105167389,
    0.07650507241487503,
    0.07617483288049698,
    0.0757305771112442,
    0.07515762746334076,
    0.07446643710136414,
    0.0736405998468399,
    0.07267746329307556,
    0.07158263772726059,
    0.07035330682992935,
    0.06896640360355377,
    0.06745250523090363,
    0.06576906889677048,
    0.06394448131322861,
    0.06196027621626854,
    0.05981665849685669,
    0.05751527100801468,
    0.05504600331187248,
    0.05240938067436218,
    0.04959786683320999,
    0.04663033038377762,
    0.043476879596710205,
    0.04014582931995392,
    0.03664181008934975,
    0.032958392053842545,
    0.0290824007242918,
    0.02503075636923313,
    0.020799707621335983,
    0.016370125114917755,
    0.01176238339394331,
    0.006963686086237431,
    0.001976560102775693,
    -0.0032086896244436502,
    -0.008571174927055836,
    -0.014128882437944412,
    -0.0198834128677845,
    -0.025822728872299194,
    -0.031953126192092896,
    -0.038277655839920044,
    -0.044780682772397995,
    -0.05148041620850563,
    -0.05837053433060646,
    -0.06544098258018494,
    -0.072694331407547,
    -0.08013729006052017,
    -0.0877547562122345,
    -0.09555333852767944,
    -0.10353295505046844,
    -0.11168269068002701,
    -0.12000779807567596,
    -0.12850028276443481,
    -0.1371551752090454,
    -0.14597664773464203,
    -0.15496070683002472,
    -0.16409587860107422,
    -0.17338082194328308,
    -0.1828172504901886,
    -0.19239667057991028,
    -0.20212501287460327,
    -0.21197359263896942,
    -0.2219652682542801,
    -0.23206909000873566,
    -0.24230168759822845,
    -0.2526480257511139,
    -0.2631053328514099,
    -0.27366340160369873,
    -0.2843214273452759,
    -0.29507166147232056,
    -0.3059098720550537,
    -0.3168278932571411,
    -0.3278113603591919,
    -0.3388722836971283,
    -0.34999141097068787,
    -0.36115899682044983,
    0.3723795413970947,
    0.383635014295578,
    0.3949211835861206,
    0.40623176097869873,
    0.41756969690322876,
    0.4289119839668274,
    0.44025537371635437,
    0.451599657535553,
    0.4629307985305786,
    0.4742453098297119,
    0.48552531003952026,
    0.49677082896232605,
    0.5079817771911621,
    0.5191234946250916,
    0.530224084854126,
    0.5412553548812866,
    0.5522051453590393,
    0.5630789399147034,
    0.5738524198532104,
    0.5845403075218201,
    0.5951123237609863,
    0.6055783629417419,
    0.6159110069274902,
    0.6261242628097534,
    0.6361979842185974,
    0.6461269855499268,
    0.6559016108512878,
    0.6655139923095703,
    0.6749663352966309,
    0.6842353343963623,
    0.6933282613754272,
    0.7022388577461243,
    0.7109410166740417,
    0.7194462418556213,
    0.7277448773384094,
    0.7358211874961853,
    0.7436828017234802,
    0.7513137459754944,
    0.7587080597877502,
    0.7658674716949463,
    0.7727780938148499,
    0.7794287800788879,
    0.785835325717926,
    0.7919735908508301,
    0.7978466153144836,
    0.8034485578536987,
    0.8087695240974426,
    0.8138191103935242,
    0.8185775876045227,
    0.8230419754981995,
    0.8272275328636169,
    0.8311038613319397,
    0.8346937298774719,
    0.8379717469215393,
    0.8409541249275208,
    0.8436238169670105,
    0.8459818363189697,
    0.8480315804481506,
    0.8497804999351501,
    0.8511971235275269,
    0.8523046970367432,
    0.8531020879745483,
    0.8535720705986023,
    0.85373854637146,
    0.8535720705986023,
    0.8531020879745483,
    0.8523046970367432,
    0.8511971235275269,
    0.8497804999351501,
    0.8480315804481506,
    0.8459818363189697,
    0.8436238169670105,
    0.8409541249275208,
    0.8379717469215393,
    0.8346937298774719,
    0.8311038613319397,
    0.8272275328636169,
    0.8230419754981995,
    0.8185775876045227,
    0.8138191103935242,
    0.8087695240974426,
    0.8034485578536987,
    0.7978466153144836,
    0.7919735908508301,
    0.785835325717926,
    0.7794287800788879,
    0.7727780938148499,
    0.7658674716949463,
    0.7587080597877502,
    0.7513137459754944,
    0.7436828017234802,
    0.7358211874961853,
    0.7277448773384094,
    0.7194462418556213,
    0.7109410166740417,
    0.7022388577461243,
    0.6933282613754272,
    0.6842353343963623,
    0.6749663352966309,
    0.6655139923095703,
    0.6559016108512878,
    0.6461269855499268,
    0.6361979842185974,
    0.6261242628097534,
    0.6159110069274902,
    0.6055783629417419,
    0.5951123237609863,
    0.5845403075218201,
    0.5738524198532104,
    0.5630789399147034,
    0.5522051453590393,
    0.5412553548812866,
    0.530224084854126,
    0.5191234946250916,
    0.5079817771911621,
    0.49677082896232605,
    0.48552531003952026,
    0.4742453098297119,
    0.4629307985305786,
    0.451599657535553,
    0.44025537371635437,
    0.4289119839668274,
    0.41756969690322876,
    0.40623176097869873,
    0.3949211835861206,
    0.383635014295578,
    0.3723795413970947,
    0.36115899682044983,
    -0.34999141097068787,
    -0.3388722836971283,
    -0.3278113603591919,
    -0.3168278932571411,
    -0.3059098720550537,
    -0.29507166147232056,
    -0.2843214273452759,
    -0.27366340160369873,
    -0.2631053328514099,
    -0.2526480257511139,
    -0.24230168759822845,
    -0.23206909000873566,
    -0.2219652682542801,
    -0.21197359263896942,
    -0.20212501287460327,
    -0.19239667057991028,
    -0.1828172504901886,
    -0.17338082194328308,
    -0.16409587860107422,
    -0.15496070683002472,
    -0.14597664773464203,
    -0.1371551752090454,
    -0.12850028276443481,
    -0.12000779807567596,
    -0.11168269068002701,
    -0.10353295505046844,
    -0.09555333852767944,
    -0.0877547562122345,
    -0.08013729006052017,
    -0.072694331407547,
    -0.06544098258018494,
    -0.05837053433060646,
    -0.05148041620850563,
    -0.044780682772397995,
    -0.038277655839920044,
    -0.031953126192092896,
    -0.025822728872299194,
    -0.0198834128677845,
    -0.014128882437944412,
    -0.008571174927055836,
    -0.0032086896244436502,
    0.001976560102775693,
    0.006963686086237431,
    0.01176238339394331,
    0.016370125114917755,
    0.020799707621335983,
    0.02503075636923313,
    0.0290824007242918,
    0.032958392053842545,
    0.03664181008934975,
    0.04014582931995392,
    0.043476879596710205,
    0.04663033038377762,
    0.04959786683320999,
    0.05240938067436218,
    0.05504600331187248,
    0.05751527100801468,
    0.05981665849685669,
    0.06196027621626854,
    0.06394448131322861,
    0.06576906889677048,
    0.06745250523090363,
    0.06896640360355377,
    0.07035330682992935,
    0.07158263772726059,
    0.07267746329307556,
    0.0736405998468399,
    0.07446643710136414,
    0.07515762746334076,
    0.0757305771112442,
    0.07617483288049698,
    0.07650507241487503,
    0.07672049105167389,
    0.07682300359010696,
    0.07681740075349808,
    0.07670935243368149,
    0.07649921625852585,
    0.0761992484331131,
    0.0758008360862732,
    0.07531373202800751,
    0.07474525272846222,
    0.07410036772489548,
    0.07336202263832092,
    0.07256826013326645,
    0.07170026749372482,
    0.07076287269592285,
    0.06976302713155746,
    0.06870438158512115,
    0.06760759651660919,
    0.0664367526769638,
    0.06522470712661743,
    0.06397158652544022,
    0.0626857802271843,
    0.06134551763534546,
    0.0599837489426136,
    0.0585915669798851,
    0.05716164410114288,
    0.05571736395359039,
    0.05424527823925018,
    0.05276307463645935,
    0.051255617290735245,
    0.049738574773073196,
    0.0482165701687336,
    0.046684302389621735,
    0.04514884203672409,
    0.043609753251075745,
    0.042064908891916275,
    0.04053491726517677,
    0.03900536894798279,
    0.03748128563165665,
    0.03596975654363632,
    0.0344620943069458,
    0.03297540917992592,
    0.03150176256895065,
    0.030050266534090042,
    0.028607217594981194,
    0.027185942977666855,
    0.025787584483623505,
    0.02441609837114811,
    0.0230680163949728,
    0.02174675464630127,
    0.020453179255127907,
    0.019187243655323982,
    0.017943337559700012,
    0.0167324710637331,
    0.015540555119514465,
    0.01439046673476696,
    0.013271821662783623,
    -0.012184999883174896,
    -0.01113155484199524,
    -0.010115021839737892,
    -0.009132533334195614,
    -0.008179822936654091,
    -0.007261581718921661,
    -0.006379229482263327,
    -0.005533721297979355,
    -0.004722259473055601,
    -0.0039401124231517315,
    -0.003193377749994397,
    -0.002482672454789281,
    -0.0018039472633972764,
    -0.0011568135814741254,
    -0.0005464280839078128,
    2.7604519345914014e-05,
    0.0005832264432683587,
    0.0010902328649535775,
    0.0015784682473167777,
    0.0020274175330996513,
    0.0024508540518581867,
    0.002844675676897168,
    0.0032091885805130005,
    0.0035401247441768646,
    0.0038456409238278866,
    0.004125164356082678,
    0.004380186088383198,
    0.00460395310074091,
    0.004810946993529797,
    0.0049839685671031475,
    0.005138227716088295,
    0.005271575879305601,
    0.005383897572755814,
    0.005475378129631281,
    0.00554043659940362,
    0.0055917128920555115,
    0.005626611411571503,
    0.005638919770717621,
    0.0056455195881426334,
    0.005622064229100943,
    0.005593802314251661,
    0.005547571461647749,
    0.005487604066729546,
    0.005419677589088678,
    0.005347168073058128,
    0.005246116779744625,
    0.005140735302120447,
    0.0050393021665513515,
    0.004913760349154472,
    0.004793256055563688,
    0.004660645965486765,
    0.004520985297858715,
    0.0043730721808969975,
    0.004226427059620619,
    0.00408197520300746,
    0.003920743241906166,
    0.0037603923119604588,
    0.003600826719775796,
    0.003441887442022562,
    0.003273961367085576,
    0.003112541977316141,
    0.002946944674476981,
    0.002787046367302537,
    0.0026201759465038776,
    0.002462561707943678,
    0.002301725558936596,
    0.002146158367395401,
    0.001984114060178399,
    0.0018348265439271927,
    0.0016868083039298654,
    0.0015443220036104321,
    0.0013902494683861732,
    0.0012577885063365102,
    0.001125015551224351,
    0.0009885987965390086,
    0.0008608443313278258,
    0.000745802593883127,
    0.0006239376380108297,
    0.0005107388715259731,
    0.0004026540264021605,
    0.0002949531190097332,
    0.00020430170116014779,
    0.00010943831148324534,
    1.3494974155037198e-05,
    -6.17334371781908e-05,
    -0.00014463809202425182,
    -0.00020983372814953327,
    -0.00028969813138246536,
    -0.00035011759609915316,
    -0.0004095121403224766,
    -0.00046063255285844207,
    -0.0005145572358742356,
    -0.0005564576131291687,
    -0.0005946119199506938,
    -0.0006341594853438437,
    -0.0006650415016338229,
    -0.0006917937425896525,
    -0.0007215391960926354,
    -0.0007319357246160507,
    -0.00075300014577806,
    -0.000763079384341836,
    -0.0007757977582514286,
    -0.00078014493919909,
    -0.0007803664775565267,
    -0.0007779869483783841,
    -0.0007834332063794136,
    -0.0007724848692305386,
    -0.000768137164413929,
    -0.0007490597781725228,
    -0.0007440941990353167,
    -0.0007255043019540608,
    -0.0007157736690714955,
    -0.0006941614556126297,
    -0.0006777690723538399,
    -0.0006540333270095289,
    -0.000631249335128814,
    -0.0006132747512310743,
    -0.0005870930617675185,
    -0.0005677802837453783,
    -0.0005466565489768982,
    -0.0005226564244367182,
    -0.000504071416798979,
    -0.0004893791046924889,
    -0.0004875228041782975,
    -0.0004947517882101238,
    -0.0005617692368105054,
    -0.0005525286542251706,
    0.0,
];

/// QMF bands below this index come from the half-rate core.
pub const SBR_START_BAND: usize = 32;
/// First QMF band above the reconstructed high band.
pub const SBR_END_BAND: usize = 56;
/// Number of SBR parameter groups.
pub const SBR_GROUPS: usize = 8;
/// QMF bands per SBR parameter group.
pub const SBR_GROUP_BANDS: usize = 3;
/// Number of time envelopes per frame.
pub const SBR_ENVS: usize = 2;
/// QMF time slots per core frame (1024 core samples / 32).
pub const SBR_SLOTS: usize = 32;
/// QMF time slots per envelope.
pub const SBR_SLOTS_PER_ENV: usize = 16;
/// Bits of SBR side information per channel and frame.
pub const SBR_BITS_PER_CHANNEL: usize = 160;
/// Bytes of SBR side information per channel and frame.
pub const SBR_BYTES_PER_CHANNEL: usize = SBR_BITS_PER_CHANNEL / 8;

/// One QMF subband sample.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}

impl Complex {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };

    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    #[inline]
    pub fn norm_sq(self) -> f32 {
        self.re * self.re + self.im * self.im
    }

    #[inline]
    fn rotate(self, mode: u8) -> Self {
        match mode & 3 {
            0 => self,
            1 => Self::new(-self.im, self.re),
            2 => Self::new(-self.re, -self.im),
            _ => Self::new(self.im, -self.re),
        }
    }
}

/// One QMF time row (64 complex subbands).
pub type QmfRow = [Complex; 64];

/// Per-channel SBR cues for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SbrChannelCue {
    /// Quantized log energies, `[env][group]`.
    pub energy: [[u8; SBR_GROUPS]; SBR_ENVS],
    /// Noise-energy fraction in 1/16 units, `[group]`.
    pub noise: [u8; SBR_GROUPS],
    /// Phase rotation (0..3) per group.
    pub rotation: [u8; SBR_GROUPS],
}

impl Default for SbrChannelCue {
    fn default() -> Self {
        Self {
            energy: [[0; SBR_GROUPS]; SBR_ENVS],
            noise: [0; SBR_GROUPS],
            rotation: [0; SBR_GROUPS],
        }
    }
}

/// Number of SBR side-information bytes for a frame.
pub fn frame_bytes(channels: usize) -> usize {
    SBR_BYTES_PER_CHANNEL * channels
}

/// Source QMF band patched into target band `band` (`32..56`).
#[inline]
pub fn source_band(band: usize) -> usize {
    if band < 44 {
        band - 16
    } else {
        band - 24
    }
}

/// Quantize a band energy to 7 bits (`0` means zero, `1..127` steps of 0.5
/// in log2 energy, covering `-8..+55`).
pub fn quantize_energy(energy: f32) -> u8 {
    if !energy.is_finite() || energy <= 0.0 {
        return 0;
    }
    let q = ((energy.log2() + 8.0) * 2.0).round() + 1.0;
    q.clamp(1.0, 127.0) as u8
}

/// Reconstruct a quantized band energy.
pub fn energy_from_code(code: u8) -> f32 {
    if code == 0 {
        0.0
    } else {
        2f32.powf((f32::from(code) - 1.0) * 0.5 - 8.0)
    }
}

struct BitPacker {
    out: Vec<u8>,
    acc: u32,
    bits: u32,
}

impl BitPacker {
    fn new(capacity: usize) -> Self {
        Self {
            out: Vec::with_capacity(capacity),
            acc: 0,
            bits: 0,
        }
    }

    fn push(&mut self, value: u8, count: u32) {
        self.acc = (self.acc << count) | u32::from(value & ((1u16 << count) - 1) as u8);
        self.bits += count;
        while self.bits >= 8 {
            self.bits -= 8;
            self.out.push((self.acc >> self.bits) as u8);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.out.push((self.acc << (8 - self.bits)) as u8);
        }
        self.out
    }
}

struct BitUnpacker<'a> {
    bytes: &'a [u8],
    pos: usize,
    acc: u32,
    bits: u32,
}

impl<'a> BitUnpacker<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            acc: 0,
            bits: 0,
        }
    }

    fn read(&mut self, count: u32) -> Option<u8> {
        while self.bits < count {
            let byte = *self.bytes.get(self.pos)?;
            self.pos += 1;
            self.acc = (self.acc << 8) | u32::from(byte);
            self.bits += 8;
        }
        self.bits -= count;
        let mask = (1u32 << count) - 1;
        Some(((self.acc >> self.bits) & mask) as u8)
    }
}

/// Pack SBR cues (fixed 18 bytes per channel).
pub fn encode_cues(cues: &[SbrChannelCue]) -> Vec<u8> {
    let mut packer = BitPacker::new(cues.len() * SBR_BYTES_PER_CHANNEL);
    for cue in cues {
        for env in 0..SBR_ENVS {
            for group in 0..SBR_GROUPS {
                packer.push(cue.energy[env][group], 7);
            }
        }
        for group in 0..SBR_GROUPS {
            packer.push(cue.noise[group], 4);
        }
        for group in 0..SBR_GROUPS {
            packer.push(cue.rotation[group], 2);
        }
    }
    packer.finish()
}

/// Unpack SBR cues (fixed 18 bytes per channel).
pub fn decode_cues(bytes: &[u8], channels: usize) -> Option<Vec<SbrChannelCue>> {
    if bytes.len() < frame_bytes(channels) {
        return None;
    }
    let mut reader = BitUnpacker::new(&bytes[..frame_bytes(channels)]);
    let mut cues = Vec::with_capacity(channels);
    for _ in 0..channels {
        let mut cue = SbrChannelCue::default();
        for env in 0..SBR_ENVS {
            for group in 0..SBR_GROUPS {
                cue.energy[env][group] = reader.read(7)?;
            }
        }
        for group in 0..SBR_GROUPS {
            cue.noise[group] = reader.read(4)?;
        }
        for group in 0..SBR_GROUPS {
            cue.rotation[group] = reader.read(2)?;
        }
        cues.push(cue);
    }
    Some(cues)
}

#[derive(Debug, Clone)]
struct QmfTables {
    cos_tab: Vec<f32>,
    sin_tab: Vec<f32>,
    sin_tab2: Vec<f32>,
    win_cos: Vec<f32>,
    win_sin: Vec<f32>,
}

impl QmfTables {
    fn new(n: usize) -> Self {
        let half = n / 2;
        let angle_scale = if n == 32 { 0.75f64 } else { 1.0f64 };
        let scale = if n == 32 { 2.0f64 } else { 1.0f64 };
        let den = n as f64;
        let cos_tab = (0..half)
            .map(|i| ((i as f64 + 0.25) * f64::from(PI) / den).cos() as f32)
            .collect();
        let sin_tab = (0..half)
            .map(|i| ((i as f64 + 0.25) * f64::from(PI) / den).sin() as f32)
            .collect();
        let sin_tab2 = (0..=half)
            .map(|i| (i as f64 * f64::from(PI) / den).sin() as f32)
            .collect();
        let win_cos = (0..n)
            .map(|i| (((i as f64 + 0.5) * angle_scale * f64::from(PI) / den).cos() * scale) as f32)
            .collect();
        let win_sin = (0..n)
            .map(|i| (((i as f64 + 0.5) * angle_scale * f64::from(PI) / den).sin() * scale) as f32)
            .collect();
        Self {
            cos_tab,
            sin_tab,
            sin_tab2,
            win_cos,
            win_sin,
        }
    }
}

fn fft_interleaved_in_place(a: &mut [f32]) {
    let m = a.len() / 2;
    if m <= 1 {
        return;
    }
    let mut re: Vec<f32> = (0..m).map(|k| a[2 * k]).collect();
    let mut im: Vec<f32> = (0..m).map(|k| a[2 * k + 1]).collect();
    let mut j = 0usize;
    for i in 1..m {
        let mut bit = m >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= m {
        let ang = -2.0 * f64::from(PI) / len as f64;
        let wlen_re = ang.cos() as f32;
        let wlen_im = ang.sin() as f32;
        let mut i = 0usize;
        while i < m {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            let half = len / 2;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
                let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;
                let nw_re = w_re * wlen_re - w_im * wlen_im;
                let w_im_new = w_re * wlen_im + w_im * wlen_re;
                w_re = nw_re;
                w_im = w_im_new;
            }
            i += len;
        }
        len <<= 1;
    }
    for k in 0..m {
        a[2 * k] = re[k];
        a[2 * k + 1] = im[k];
    }
}

fn harmonic_transform(a: &mut [f32], tables: &QmfTables, kind: u8) {
    let n = a.len();
    let v4 = n / 2;
    let v5 = v4 / 2;
    for j in 0..v5 {
        let l0 = a[2 * j];
        let l1 = a[2 * j + 1];
        let r0 = a[n - 1 - 2 * j];
        let r1 = a[n - 2 - 2 * j];
        let cj = tables.cos_tab[j];
        let sj = tables.sin_tab[j];
        let km = v4 - 1 - j;
        let cm = tables.cos_tab[km];
        let sm = tables.sin_tab[km];
        if kind == 1 {
            a[2 * j] = sj * r0 + cj * l0;
            a[2 * j + 1] = cj * r0 - sj * l0;
            a[n - 2 - 2 * j] = cm * r1 + sm * l1;
            a[n - 1 - 2 * j] = cm * l1 - sm * r1;
        } else {
            a[2 * j] = sj * r0 - cj * l0;
            a[2 * j + 1] = cj * r0 + sj * l0;
            a[n - 2 - 2 * j] = sm * l1 - cm * r1;
            a[n - 1 - 2 * j] = sm * r1 + cm * l1;
        }
    }
    fft_interleaved_in_place(a);
    let sin2 = &tables.sin_tab2;
    let mut v16 = sin2[0];
    let mut v17 = sin2[v4];
    for it in 0..v5 {
        let i0 = 2 * it;
        let i1 = n - 2 - 2 * it;
        let i2 = n - 1 - 2 * it;
        let v20 = a[i0];
        let v21 = a[i0 + 1];
        let v25 = a[i1];
        let v27 = a[i2];
        if kind == 1 {
            a[i0] = v16 * v21 + v17 * v20;
            a[i2] = v16 * v20 - v17 * v21;
            v16 = sin2[it + 1];
            v17 = sin2[v4 - 1 - it];
            a[i1] = v16 * v25 + v17 * v27;
            a[i0 + 1] = v17 * v25 - v16 * v27;
        } else {
            a[i2] = -(v21 * v16 + v20 * v17);
            a[i0] = -(v20 * v16 - v21 * v17);
            v16 = sin2[it + 1];
            v17 = sin2[v4 - 1 - it];
            a[i0 + 1] = -(v25 * v16 + v27 * v17);
            a[i1] = -(v25 * v17 - v27 * v16);
        }
    }
}

#[derive(Debug, Clone)]
struct QmfAnalysis32 {
    tables: QmfTables,
    history: [f32; 288],
}

impl QmfAnalysis32 {
    fn new() -> Self {
        Self {
            tables: QmfTables::new(32),
            history: [0.0; 288],
        }
    }

    fn analyze_frame(&mut self, core_samples: &[f32]) -> Vec<QmfRow> {
        let n = core_samples.len().min(1024);
        let mut full = vec![0.0f32; 288 + 1024];
        full[..288].copy_from_slice(&self.history);
        full[288..288 + n].copy_from_slice(&core_samples[..n]);
        let mut rows = vec![[Complex::ZERO; 64]; SBR_SLOTS];
        let proto = &QMF_PROTO;
        for (step, row) in rows.iter_mut().enumerate() {
            let window = &full[step * 32..step * 32 + 320];
            let mut buf = [0.0f32; 64];
            for block in 0..5 {
                for j in 0..64 {
                    let v = window[64 * block + j] * proto[1 + 128 * block + 2 * j];
                    buf[63 - j] += v;
                }
            }
            let mut u = [0.0f32; 32];
            let mut w = [0.0f32; 32];
            for i in 0..32 {
                u[i] = buf[i] - buf[63 - i];
                w[i] = buf[i] + buf[63 - i];
            }
            harmonic_transform(&mut u, &self.tables, 1);
            harmonic_transform(&mut w, &self.tables, 2);
            for i in 0..32 {
                let wc = self.tables.win_cos[i];
                let ws = self.tables.win_sin[i];
                let re = u[i] * wc + w[i] * ws;
                let im = w[i] * wc - u[i] * ws;
                row[i] = Complex::new(re, im);
            }
        }
        self.history.copy_from_slice(&full[full.len() - 288..]);
        rows
    }
}

#[derive(Debug, Clone)]
struct QmfAnalysis64 {
    tables: QmfTables,
    history: [f32; 576],
}

impl QmfAnalysis64 {
    fn new() -> Self {
        Self {
            tables: QmfTables::new(64),
            history: [0.0; 576],
        }
    }

    fn analyze_frame(&mut self, samples: &[f32]) -> Vec<QmfRow> {
        let n = samples.len().min(2048);
        let mut full = vec![0.0f32; 576 + 2048];
        full[..576].copy_from_slice(&self.history);
        full[576..576 + n].copy_from_slice(&samples[..n]);
        let mut rows = vec![[Complex::ZERO; 64]; SBR_SLOTS];
        let proto = &QMF_PROTO;
        for (step, row) in rows.iter_mut().enumerate() {
            let window = &full[step * 64..step * 64 + 640];
            let mut buf = [0.0f32; 128];
            for block in 0..5 {
                for j in 0..128 {
                    let v = window[128 * block + j] * proto[128 * block + j];
                    buf[127 - j] += v;
                }
            }
            let mut u = [0.0f32; 64];
            let mut w = [0.0f32; 64];
            for i in 0..64 {
                u[i] = buf[i] - buf[127 - i];
                w[i] = buf[i] + buf[127 - i];
            }
            harmonic_transform(&mut u, &self.tables, 1);
            harmonic_transform(&mut w, &self.tables, 2);
            for i in 0..64 {
                let wc = self.tables.win_cos[i];
                let ws = self.tables.win_sin[i];
                row[i] = Complex::new(u[i] * wc + w[i] * ws, w[i] * wc - u[i] * ws);
            }
        }
        self.history.copy_from_slice(&full[full.len() - 576..]);
        rows
    }
}

#[derive(Debug, Clone)]
struct QmfSynthesis64 {
    tables: QmfTables,
    history: [f32; 640],
}

impl QmfSynthesis64 {
    fn new() -> Self {
        Self {
            tables: QmfTables::new(64),
            history: [0.0; 640],
        }
    }

    fn synthesize_frame(&mut self, rows: &[QmfRow]) -> Vec<f32> {
        let n = 64usize;
        let mut out = Vec::with_capacity(SBR_SLOTS * n);
        let scale = -1.0f32 / 64.0f32;
        let mut buf = [0.0f32; 128];
        let proto = &QMF_PROTO;
        for row in rows.iter().take(SBR_SLOTS) {
            for i in 0..n {
                buf[i] = scale * row[i].re;
                buf[n + i] = scale * row[i].im;
            }
            {
                let (first, second) = buf.split_at_mut(n);
                harmonic_transform(first, &self.tables, 1);
                harmonic_transform(second, &self.tables, 2);
            }
            for i in 0..n / 2 {
                let a = buf[i];
                let b = buf[n + i];
                let c = buf[2 * n - 1 - i];
                let d = buf[n - 1 - i];
                buf[i] = a - b;
                buf[n - 1 - i] = d - c;
                buf[2 * n - 1 - i] = -(b + a);
                buf[n + i] = -(d + c);
            }
            for block in 0..4 {
                let base = block * 2 * n;
                for j in 0..2 * n {
                    self.history[base + j] += proto[base + j] * buf[2 * n - 1 - j];
                }
            }
            for i in 0..n {
                self.history[512 + i] += proto[512 + i] * buf[2 * n - 1 - i];
            }
            for j in 0..n {
                out.push(self.history[639 - j] + buf[j] * proto[639 - j]);
            }
            let mut shifted = [0.0f32; 640];
            shifted[n..].copy_from_slice(&self.history[..640 - n]);
            self.history = shifted;
        }
        out
    }
}

fn noise_table() -> &'static [Complex; 512] {
    static TABLE: OnceLock<[Complex; 512]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut state = 0x1234_5678u32;
        let mut table = [Complex::ZERO; 512];
        for slot in &mut table {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let u = (state >> 8) as f32 / (1u32 << 24) as f32;
            let angle = u * 2.0 * PI;
            *slot = Complex::new(angle.cos(), angle.sin());
        }
        table
    })
}

/// Encoder-side QMF state.
#[derive(Debug, Clone)]
pub struct SbrEncoder {
    core: Vec<QmfAnalysis32>,
    full: Vec<QmfAnalysis64>,
}

impl SbrEncoder {
    pub fn new(channels: usize) -> Self {
        Self {
            core: (0..channels).map(|_| QmfAnalysis32::new()).collect(),
            full: (0..channels).map(|_| QmfAnalysis64::new()).collect(),
        }
    }

    /// Analyze one frame. `core_pcm` is 1024 half-rate samples per channel,
    /// `full_pcm` is the aligned 2048 full-rate samples per channel.
    pub fn analyze_frame(
        &mut self,
        core_pcm: &[Vec<f64>],
        full_pcm: &[Vec<f64>],
    ) -> Vec<SbrChannelCue> {
        let mut cues = Vec::with_capacity(self.core.len());
        for ch in 0..self.core.len() {
            let core_f32: Vec<f32> = core_pcm
                .get(ch)
                .map(|v| v.iter().map(|&x| x as f32).collect())
                .unwrap_or_default();
            let full_f32: Vec<f32> = full_pcm
                .get(ch)
                .map(|v| v.iter().map(|&x| x as f32).collect())
                .unwrap_or_default();
            let core_rows = self.core[ch].analyze_frame(&core_f32);
            let full_rows = self.full[ch].analyze_frame(&full_f32);
            let mut cue = SbrChannelCue::default();
            for env in 0..SBR_ENVS {
                let q0 = env * SBR_SLOTS_PER_ENV;
                let q1 = q0 + SBR_SLOTS_PER_ENV;
                for group in 0..SBR_GROUPS {
                    let first = SBR_START_BAND + group * SBR_GROUP_BANDS;
                    let mut target = 0.0f32;
                    for t in q0..q1 {
                        for band in first..first + SBR_GROUP_BANDS {
                            target += full_rows[t][band].norm_sq();
                        }
                    }
                    cue.energy[env][group] = quantize_energy(target);
                }
            }
            for group in 0..SBR_GROUPS {
                let first = SBR_START_BAND + group * SBR_GROUP_BANDS;
                let mut src_energy = 0.0f32;
                let mut target_energy = 0.0f32;
                let mut dot = [0.0f32; 4];
                for t in 0..SBR_SLOTS {
                    for band in first..first + SBR_GROUP_BANDS {
                        let src = core_rows[t][source_band(band)];
                        let tgt = full_rows[t][band];
                        src_energy += src.norm_sq();
                        target_energy += tgt.norm_sq();
                        for (rot, slot) in dot.iter_mut().enumerate() {
                            let r = src.rotate(rot as u8);
                            *slot += tgt.re * r.re + tgt.im * r.im;
                        }
                    }
                }
                let mut best_rot = 0usize;
                let mut best_dot = f32::NEG_INFINITY;
                for (rot, &value) in dot.iter().enumerate() {
                    if value > best_dot {
                        best_dot = value;
                        best_rot = rot;
                    }
                }
                cue.rotation[group] = best_rot as u8;
                let frac = if src_energy > 1e-20 && target_energy > 1e-20 {
                    (1.0 - (best_dot * best_dot) / (src_energy * target_energy)).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                cue.noise[group] = (frac * 15.0).round() as u8;
            }
            cues.push(cue);
        }
        cues
    }
}

/// Decoder-side QMF state.
#[derive(Debug, Clone)]
pub struct SbrDecoder {
    analysis: Vec<QmfAnalysis32>,
    synthesis: Vec<QmfSynthesis64>,
    noise_phase: Vec<u32>,
}

impl SbrDecoder {
    pub fn new(channels: usize) -> Self {
        Self {
            analysis: (0..channels).map(|_| QmfAnalysis32::new()).collect(),
            synthesis: (0..channels).map(|_| QmfSynthesis64::new()).collect(),
            noise_phase: vec![0; channels],
        }
    }

    /// Reconstruct 2048 full-rate samples per channel from a 1024-sample
    /// half-rate core frame and its cues.
    pub fn decode_frame(&mut self, core_pcm: &[Vec<f64>], cues: &[SbrChannelCue]) -> Vec<Vec<f64>> {
        let table = noise_table();
        let mut out = Vec::with_capacity(self.analysis.len());
        for ch in 0..self.analysis.len() {
            let core_f32: Vec<f32> = core_pcm
                .get(ch)
                .map(|v| v.iter().map(|&x| x as f32).collect())
                .unwrap_or_default();
            let mut rows = self.analysis[ch].analyze_frame(&core_f32);
            let cue = cues.get(ch).copied().unwrap_or_default();
            for env in 0..SBR_ENVS {
                let q0 = env * SBR_SLOTS_PER_ENV;
                let q1 = q0 + SBR_SLOTS_PER_ENV;
                for group in 0..SBR_GROUPS {
                    let first = SBR_START_BAND + group * SBR_GROUP_BANDS;
                    let target_energy = energy_from_code(cue.energy[env][group]);
                    let mut src_energy = 0.0f32;
                    for t in q0..q1 {
                        for band in first..first + SBR_GROUP_BANDS {
                            src_energy += rows[t][source_band(band)].norm_sq();
                        }
                    }
                    let gain = if src_energy > 1e-20 {
                        (target_energy / src_energy).sqrt()
                    } else {
                        0.0
                    };
                    let noise_ratio = f32::from(cue.noise[group]) / 16.0;
                    let noise_amp = (target_energy * noise_ratio
                        / ((q1 - q0) * SBR_GROUP_BANDS) as f32)
                        .max(0.0)
                        .sqrt();
                    let rotation = cue.rotation[group];
                    for t in q0..q1 {
                        for band in first..first + SBR_GROUP_BANDS {
                            let src = rows[t][source_band(band)].rotate(rotation);
                            let mut re = src.re * gain;
                            let mut im = src.im * gain;
                            if noise_amp > 0.0 {
                                self.noise_phase[ch] = self.noise_phase[ch].wrapping_add(1);
                                let noise = table[(self.noise_phase[ch] as usize) & 511];
                                re += noise.re * noise_amp;
                                im += noise.im * noise_amp;
                            }
                            rows[t][band] = Complex::new(re, im);
                        }
                    }
                }
            }
            let pcm = self.synthesis[ch].synthesize_frame(&rows);
            out.push(pcm.into_iter().map(f64::from).collect());
        }
        out
    }
}

/// Simple symmetric low-pass FIR used by the encoder before 2x decimation.
pub fn downsample_2x(samples: &[f64], cutoff_cycles: f64) -> Vec<f64> {
    const TAPS: usize = 31;
    const HALF: usize = TAPS / 2;
    let fc = cutoff_cycles.clamp(0.01, 0.49);
    let mut h = [0.0f64; TAPS];
    let mut sum = 0.0;
    for (i, slot) in h.iter_mut().enumerate() {
        let m = i as f64 - HALF as f64;
        let sinc = if m.abs() < 1e-12 {
            2.0 * fc
        } else {
            (2.0 * std::f64::consts::PI * fc * m).sin() / (std::f64::consts::PI * m)
        };
        let window = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (TAPS - 1) as f64).cos();
        *slot = sinc * window;
        sum += *slot;
    }
    if sum.abs() > 1e-12 {
        for value in &mut h {
            *value /= sum;
        }
    }
    let out_len = (samples.len() + 1) / 2;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let center = (2 * i) as isize;
        let mut acc = 0.0;
        for (k, &coef) in h.iter().enumerate() {
            let idx = center + k as isize - HALF as isize;
            if idx >= 0 && (idx as usize) < samples.len() {
                acc += coef * samples[idx as usize];
            }
        }
        out.push(acc);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cues_round_trip() {
        let mut a = SbrChannelCue::default();
        let mut b = SbrChannelCue::default();
        for env in 0..SBR_ENVS {
            for group in 0..SBR_GROUPS {
                a.energy[env][group] = ((env * 17 + group * 7 + 1) % 128) as u8;
                b.energy[env][group] = ((env * 11 + group * 13 + 3) % 128) as u8;
            }
        }
        for group in 0..SBR_GROUPS {
            a.noise[group] = (group * 2) as u8 % 16;
            b.noise[group] = (group + 5) as u8 % 16;
            a.rotation[group] = (group % 4) as u8;
            b.rotation[group] = ((group + 2) % 4) as u8;
        }
        let bytes = encode_cues(&[a, b]);
        assert_eq!(bytes.len(), frame_bytes(2));
        let decoded = decode_cues(&bytes, 2).expect("decode");
        assert_eq!(decoded, vec![a, b]);
    }

    #[test]
    fn qmf_low_band_round_trip() {
        let mut analysis = QmfAnalysis32::new();
        let mut synthesis = QmfSynthesis64::new();
        let mut out = Vec::new();
        for frame in 0..4 {
            let core: Vec<f32> = (0..1024)
                .map(|i| {
                    let t = (frame * 1024 + i) as f32 / 22_050.0;
                    (2.0 * PI * 440.0 * t).sin() * 6000.0
                })
                .collect();
            let rows = analysis.analyze_frame(&core);
            out.extend(synthesis.synthesize_frame(&rows));
        }
        let energy: f32 = out.iter().skip(2048).map(|v| v * v).sum();
        assert!(energy > 1.0e8, "QMF round-trip produced too little energy");
    }
}
