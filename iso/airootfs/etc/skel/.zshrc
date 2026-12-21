# Nonix default zshrc
source /usr/share/zsh/plugins/zsh-autosuggestions/zsh-autosuggestions.zsh 2>/dev/null
source /usr/share/zsh/plugins/zsh-syntax-highlighting/zsh-syntax-highlighting.zsh 2>/dev/null

# Prompt — red Nonix theme
PROMPT='%F{red}[%n@%m %1~]%f %# '

# Aliases
alias ls='ls --color=auto'
alias ll='ls -lah'
alias grep='grep --color=auto'
alias update='sudo pacman -Syu'
alias install='sudo pacman -S'
alias remove='sudo pacman -Rns'
alias search='pacman -Ss'
alias store='nonix-store'

# If live ISO and first login, offer installer
if [ -f /etc/nonix/live ] && [ -z "$NONIX_INSTALLER_SHOWN" ]; then
    export NONIX_INSTALLER_SHOWN=1
    echo ""
    echo -e "\033[31m╔══════════════════════════════════════╗\033[0m"
    echo -e "\033[31m║      Welcome to Nonix Live           ║\033[0m"
    echo -e "\033[31m╚══════════════════════════════════════╝\033[0m"
    echo ""
    echo "Type 'nonixinstall' to start the installer."
    echo "Type 'exit' to get a shell."
    echo ""
    nonixinstall
fi
