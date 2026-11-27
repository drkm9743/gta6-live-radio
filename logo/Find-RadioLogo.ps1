# Find-RadioLogo.ps1 — finds which texture (tex_NNNNN, as TTPF Studio numbers them) holds each
# station logo in data\ttdb\ui\ttdb_ui.ttpf. Texture names are stored as MurmurHash3 x64-128
# (seed 0) of "radio_<station>"; the hashes below are precomputed for every station.
#   .\Find-RadioLogo.ps1 -Game 'D:\GTA6'                       # all stations
#   .\Find-RadioLogo.ps1 -Game 'D:\GTA6' -Station radio_vice_city_fm
param([Parameter(Mandatory)][string]$Game, [string]$Station = '')
$names = [ordered]@{
    'radio_afrobank_fm' = @('a9f0c7e3951a62e2', 'a238210717909979', '58c099993afd9648', '5b1e8753d59bbc84')
    'radio_back_country' = @('e9165d5ef981d091', '70cd4f2d35211bc2', 'f1a66d5bb3520684', '4ce478394fa84b66', '5d4e68bb97c70c77', '1f63f0f5ad553a69')
    'radio_circoloco' = @('1e309f2c63eeb493', 'a1106346bd3ca87b', '5dee629dda5411bb', 'b0e1e3e4a50e1619', 'c7527143bb09191f', '3a7435e5d48ccc57')
    'radio_cocoteo_fm' = @('1047634647d264e3', '7be00ea9f5be3bd0', 'c868cc1f4660e482', 'f2618645eb4f1663')
    'radio_dirty_south_classics' = @('2e4eface3675392e', 'ba8e7262380909b6', 'f9e04a0e79f8a03a', '1156c0c327f27f1f', 'aab9ae971cd227a5', '9529735d7681c90a')
    'radio_emotion' = @('c17c29bfcf53a50c', 'e2fafc42251d54b1', '8d9d729d225545d5', 'f01f93c2a0cf397e', '5fd8d3bb97450b01', '56e9dbfaf0ccb9c3')
    'radio_flash_fm' = @('3deba55f48dff63c', '1fd55f27abbb240d', '5f127ac4d2378050', 'e869522e4ba96f25')
    'radio_gloriana_blues' = @('2c53570927ddeffb', 'e6c34af3b332b310', 'e1ac92465d3f0927', 'fc80c71c3b5f82df', '6060fdae55b58597', 'c5cb02cb2baa9b07')
    'radio_honey_fm' = @('fd6bf09db2eff2d0', 'f3e731dd2d75cdc9', 'b4429f8be9cc4029', 'a9024a1cc0bb3e80')
    'radio_kaleidoscope_fm' = @('44cebeae66d04ce1', 'dfcfc44860737414', 'de373e51e225568f', '49b9a4fd3b11063b')
    'radio_la_ola' = @('126e65a7c5022869', 'b889fff6e8676cc5', '1208e294b679b0e1', 'aea6e851d339e5b0', '312c92b53e6a991a', 'e1b4d644e56917aa', '7a306a35509907da', 'd03485e280be9f07', '9776d14e09ed552e', '2d23bf45bb84c8cd')
    'radio_leonida_jazz_radio' = @('df185c9957cd03f7', '74bbcf6e1ae18f6a', 'ba05ab4c4eeb3867', '63a903e94c8b99e3', '713111be1e126790', '3940b00dc6402c06')
    'radio_mudclub' = @('4565e7460cd71e92', '4ff80068f2b906f4', 'cb77a20e0d83632d', '0e5a57b52fcce091', '7f323d0717e295ab', '948241f6b37f5846', '730e2373a0085dad', '77453a2a12d10ad1', '959d258cb5b4b9c3', '3e41f18fbef18fff')
    'radio_on_u' = @('c5f0175e7adb39d0', '5da54e0b5c7213a2', 'e731bbb2140a7956', 'aa57c1a0c7a9edf7', '4b761177363b880a', '1d4113a7c70e12d2', 'ed0dacb9e11dff39', 'd6d451768274e3ce', '9776d14e09ed552e', '2d23bf45bb84c8cd')
    'radio_stockyard_fm' = @('105acb2a26a0e144', 'ec3a6520a9dcad55', '97cc49c35a409a27', '2ef07c298892202d')
    'radio_symphony_fm' = @('998ce7caf79b6b77', '5d381c7071445cb3', '5526bffa0e0059e6', 'b1f707b905f4f9ec')
    'radio_the_chamber' = @('a5832a72153db6a1', '2d5519a769074680', '878f591d3b14a67a', '9b841d93f04d749f', 'cacff96efd657f95', '99b5251fc71c41a0', 'd57f089ba62bcc22', '9699c28d33815264', '20ac819bd431d701', '11338dd2ddb511ac')
    'radio_the_vault' = @('718dc4e912037335', '9ebdcb4ec8229561', 'b44aa50f06c25f07', '878f591d3b14a67a', '9b841d93f04d749f', '3bd5a8768a21b1f3', '5ad30464cecd2e1f', '7936c4b9796c7d20', '9b7c72730b5efdd6')
    'radio_the_wipe' = @('16e5aaf4681f32fd', '3d174543ffe5c959', '878f591d3b14a67a', '9b841d93f04d749f', '7257b53934f5e08a', '0864e6dd36d96d14')
    'radio_v_rock' = @('0becec32ec868791', 'dc8674d1fb08d869', '07afe396f23c2730', 'a27ab650f7bef41b')
    'radio_vcrr' = @('d7e05effc431294a', 'b43039d5ceb44588')
    'radio_vice_city_fm' = @('c176ec7c3d4760fc', '30c76ac9075f5a41', '35f093e09733ee16', '6a6908995fb9362c', '5849eea208be8dcf', '88b9a79583d019ce')
    'radio_wktt' = @('1f5a153c36033d58', 'fe9d6ac96a2a562b')
    'radio_wwfm' = @('2ec7ee1c076da212', 'b27730a28fd3a76c', '4359c7f4810a61c7', '4333f0a104b8e4c7', 'bca90d56aa502fe6', '3a88034f5036dcf2')
}
$pool = Join-Path $Game 'data\ttdb\ui\ttdb_ui.ttpf'
$want = @{}
foreach ($s in $names.Keys) {
    if ($Station -and $s -ne $Station) { continue }
    foreach ($x in $names[$s]) { $want[[Convert]::ToUInt64($x, 16)] = $s }
}
if (-not $want.Count) { throw "unknown station '$Station'" }
$fs = [IO.File]::OpenRead($pool)
try {
    $br = New-Object IO.BinaryReader($fs)
    if ([Text.Encoding]::ASCII.GetString($br.ReadBytes(4)) -ne 'RDS5') { throw "$pool is not an RDS5 texture pool" }
    $count = $br.ReadUInt32()
    $etpf = [long][math]::Ceiling((24 + ($count - 1) * 8) / 256.0) * 256
    $fs.Position = $etpf
    if ([Text.Encoding]::ASCII.GetString($br.ReadBytes(4)) -ne 'ETPF') { throw "no ETPF table at $etpf" }
    $fs.Position = $etpf + 8; $n = $br.ReadUInt32()
    $fs.Position = $etpf + 16
    $desc = $br.ReadBytes($n * 16); $hashes = $br.ReadBytes($n * 8)
    $rows = for ($k = 0; $k -lt $n; $k++) {
        $h = [BitConverter]::ToUInt64($hashes, $k * 8)
        if ($want.ContainsKey($h)) {
            $a = [BitConverter]::ToUInt32($desc, $k * 16)
            [pscustomobject]@{ Station = $want[$h]; Texture = ('tex_{0:D5}' -f $k); Size = ('{0}x{1}' -f (($a -band 0x3FFF) + 1), ((($a -shr 14) -band 0x3FFF) + 1)) }
        }
    }
    if ($rows) { $rows | Sort-Object Station | Format-Table -AutoSize } else { 'no logo found' }
} finally { $fs.Dispose() }
