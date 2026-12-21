#!/usr/bin/env bash
# Nonix ISO profile for mkarchiso / artools

iso_name="nonix"
iso_label="NONIX_$(date +%Y%m)"
iso_publisher="Nonix <https://github.com/pabl0conepc-alt/Nonix>"
iso_application="Nonix Linux Live/Install Media"
iso_version="$(date +%Y.%m.%d)"
install_dir="nonix"
buildmodes=('iso')
bootmodes=(
    'uefi-x64.systemd-boot.esp'
    'uefi-x64.grub.esp'
    'bios.syslinux.mbr'
    'bios.syslinux.eltorito'
)
arch="x86_64"
pacman_conf="pacman.conf"
airootfs_image_type="squashfs"
airootfs_image_tool_options=('-comp' 'zstd' '-Xcompression-level' '15' '-b' '1M')
file_permissions=(
    ["/etc/shadow"]="0:0:400"
    ["/etc/gshadow"]="0:0:400"
    ["/root"]="0:0:750"
)
