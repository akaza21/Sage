const DANGEROUS_EXTENSIONS: &str = "\
    ade adp app appcontent-ms appimage appinstaller application appref-ms appx appxbundle asp \
    bas bat cab cdxml cer chm cmd cnt com command cpl crt crx csh deb der desktop \
    desktopthemepack diagcab dll dmg docm dotm exe fon fxp gadget glk grp hlp hpj hta htt img \
    inf ins iso isp its jar jnlp job js jse ksh library-ms lnk local mad maf mag mam manifest \
    maq mar mas mat mau mav maw mcf mda mdb mde mdt mdw mdz mht mhtml mmc mof mpkg msc msh msh1 \
    msh1xml msh2 msh2xml mshxml msi msix msixbundle msp msrcincident mst msu mui nsh ocx ops osd \
    oxt partial pcd pif pkg pl plg potm ppam ppsm pptm prf prg printerexport ps1 ps1xml ps2 \
    ps2xml psc1 psc2 psd1 psdm1 psm1 pssc py pyc pyd pyo pyw pyz pyzw rb rbw rdp reg rpm run scf \
    scr sct search-ms settingcontent-ms sh shb shs sldm sys tcl terminal theme themepack tool \
    url vb vbe vbp vbs vhd vhdx vsmacros vsto vstx vsw webpnp website workflow ws wsb wsc wsf \
    wsh xbap xla xlam xll xlm xlsb xlsm xltm xnk xrm-ms";

const DANGEROUS_MIME_TYPES: &str = "\
    application/hta application/java-archive application/vnd.microsoft.portable-executable \
    application/vnd.ms-cab-compressed application/x-bat application/x-csh application/x-dosexec \
    application/x-java-jnlp-file application/x-ms-application application/x-ms-installer \
    application/x-ms-shortcut application/x-msdos-program application/x-msdownload \
    application/x-msi application/x-powershell application/x-sh application/x-shellscript \
    text/x-sh text/vbscript";

const RESERVED_STEMS: &str = "\
    con conin$ conout$ prn aux nul com\u{b9} com\u{b2} com\u{b3} lpt\u{b9} lpt\u{b2} lpt\u{b3} \
    com1 com2 com3 com4 com5 com6 com7 com8 com9 lpt1 lpt2 lpt3 lpt4 lpt5 lpt6 lpt7 lpt8 lpt9";

fn listed(names: &str, name: &str) -> bool {
    names.split_ascii_whitespace().any(|listed| listed == name)
}

pub(crate) fn is_reserved_stem(stem: &str) -> bool {
    listed(RESERVED_STEMS, &stem.to_ascii_lowercase())
}

pub fn is_dangerous(file_name: &str) -> bool {
    let name = file_name.trim_end_matches(['.', ' ']);
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        let extension = extension.to_ascii_lowercase();
        listed(DANGEROUS_EXTENSIONS, &extension)
    })
}

pub fn is_dangerous_mime(mime: &str) -> bool {
    let essence = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    listed(DANGEROUS_MIME_TYPES, &essence)
}
