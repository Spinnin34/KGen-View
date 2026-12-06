param(
    [string]$Directory = (Join-Path $PSScriptRoot '..\target\performance-fixtures'),
    [switch]$LargePng,
    [switch]$LargeFolders
)
$ErrorActionPreference = 'Stop'
$Directory = [IO.Path]::GetFullPath($Directory)
[void][IO.Directory]::CreateDirectory($Directory)
Add-Type -AssemblyName System.Drawing
if (-not ('KGenFixtureGenerator' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;
public static class KGenFixtureGenerator {
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern bool CreateHardLink(string name, string existing, IntPtr reserved);
    public static void Noise(IntPtr pointer, int stride, int width, int height) {
        var row=new byte[width*3];uint state=123456789;
        for (int y=0;y<height;y++) {
            for (int x=0;x<width;x++) {
                state=unchecked(state*1664525+1013904223);byte noise=(byte)(state>>24);int offset=x*3;
                row[offset]=(byte)((x*255/width+noise)/2);
                row[offset+1]=(byte)((y*255/height+noise)/2);row[offset+2]=noise;
            }
            Marshal.Copy(row,0,IntPtr.Add(pointer,y*stride),row.Length);
        }
    }
    public static void EmbedExifThumbnail(string source, string destination, byte[] thumbnail) {
        if (thumbnail == null || thumbnail.Length == 0) throw new ArgumentException("Thumbnail is empty.");
        const uint ifd1Offset = 14;
        const uint thumbnailOffset = 44;
        byte[] tiff;
        using (var data = new MemoryStream())
        using (var writer = new BinaryWriter(data)) {
            writer.Write((byte)'I'); writer.Write((byte)'I'); writer.Write((ushort)42); writer.Write((uint)8);
            writer.Write((ushort)0); writer.Write(ifd1Offset);
            writer.Write((ushort)2);
            writer.Write((ushort)0x0201); writer.Write((ushort)4); writer.Write((uint)1); writer.Write(thumbnailOffset);
            writer.Write((ushort)0x0202); writer.Write((ushort)4); writer.Write((uint)1); writer.Write((uint)thumbnail.Length);
            writer.Write((uint)0);
            writer.Write(thumbnail);
            tiff = data.ToArray();
        }
        byte[] prefix = new byte[] { 69, 120, 105, 102, 0, 0 };
        int segmentLength = prefix.Length + tiff.Length + 2;
        if (segmentLength > ushort.MaxValue) throw new ArgumentException("EXIF thumbnail is too large.");
        using (var input = File.OpenRead(source))
        using (var output = File.Create(destination)) {
            byte[] soi = new byte[2];
            if (input.Read(soi, 0, soi.Length) != soi.Length || soi[0] != 0xff || soi[1] != 0xd8)
                throw new InvalidDataException("Source is not a JPEG image.");
            output.Write(soi, 0, soi.Length);
            output.WriteByte(0xff); output.WriteByte(0xe1);
            output.WriteByte((byte)(segmentLength >> 8)); output.WriteByte((byte)segmentLength);
            output.Write(prefix, 0, prefix.Length);
            output.Write(tiff, 0, tiff.Length);
            input.CopyTo(output);
        }
    }
    public static void Folder(string directory, string image, int count) {
        Directory.CreateDirectory(directory);
        for (int index=0; index<count; index++) {
            string destination = Path.Combine(directory, "image"+index.ToString("D6")+".png");
            string seed=Path.Combine(directory,"_seed"+(index/1000).ToString("D3")+".dat");
            if (!File.Exists(seed)) File.Copy(image,seed);
            if (!File.Exists(destination) && !CreateHardLink(destination, seed, IntPtr.Zero))
                throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        }
    }
}
'@
}
function New-FixtureImage {
    param([string]$Path,[int]$Width,[int]$Height,[bool]$Png)
    if (Test-Path -LiteralPath $Path) { return }
    $Image=[Drawing.Bitmap]::new($Width,$Height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $Rectangle=[Drawing.Rectangle]::new(0,0,$Width,$Height)
        $Data=$Image.LockBits($Rectangle,[Drawing.Imaging.ImageLockMode]::WriteOnly,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
        try { [KGenFixtureGenerator]::Noise($Data.Scan0,$Data.Stride,$Width,$Height) }
        finally { $Image.UnlockBits($Data) }
        $Format=if ($Png) { [Drawing.Imaging.ImageFormat]::Png } else { [Drawing.Imaging.ImageFormat]::Jpeg }
        $Image.Save($Path,$Format)
    } finally { $Image.Dispose() }
}
foreach ($Size in @(@('2mp',1920,1080), @('24mp',6000,4000), @('60mp',10000,6000))) {
    New-FixtureImage (Join-Path $Directory "photo-$($Size[0]).jpg") $Size[1] $Size[2] $false
    if ($Size[0] -eq '2mp' -or $LargePng) {
        New-FixtureImage (Join-Path $Directory "photo-$($Size[0]).png") $Size[1] $Size[2] $true
    }
}
$ThumbnailSource = Join-Path $Directory 'photo-60mp.jpg'
$ThumbnailPath = Join-Path $Directory 'photo-60mp-with-thumbnail.jpg'
if ((Test-Path -LiteralPath $ThumbnailSource) -and -not (Test-Path -LiteralPath $ThumbnailPath)) {
    $Image = [Drawing.Image]::FromFile($ThumbnailSource)
    try {
        $Scale = [Math]::Min(512.0 / $Image.Width, 512.0 / $Image.Height)
        $ThumbWidth = [Math]::Max(1, [int][Math]::Round($Image.Width * $Scale))
        $ThumbHeight = [Math]::Max(1, [int][Math]::Round($Image.Height * $Scale))
        $Thumbnail = $Image.GetThumbnailImage($ThumbWidth, $ThumbHeight, $null, [IntPtr]::Zero)
        $Stream = [IO.MemoryStream]::new()
        try {
            $Thumbnail.Save($Stream, [Drawing.Imaging.ImageFormat]::Jpeg)
            [KGenFixtureGenerator]::EmbedExifThumbnail($ThumbnailSource, $ThumbnailPath, $Stream.ToArray())
        } finally {
            $Stream.Dispose()
            $Thumbnail.Dispose()
        }
    } finally { $Image.Dispose() }
}
if ($LargeFolders) {
    $TinyImage = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\resources\kgen-view-logo.png'))
    foreach ($Count in @(10000,100000)) {
        [KGenFixtureGenerator]::Folder((Join-Path $Directory "folder-$Count"), $TinyImage, $Count)
    }
}
Write-Output "Imágenes reproducibles: $Directory"
Write-Output 'Los archivos existentes se conservan. Las carpetas grandes usan enlaces físicos agrupados en un volumen NTFS.'
