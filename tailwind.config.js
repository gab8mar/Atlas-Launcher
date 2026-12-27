/** @type {import('tailwindcss').Config} */
export default {
  content: [
    "./index.html",
    "./src/**/*.{js,ts,jsx,tsx}",
  ],
  theme: {
    extend: {
      colors: {
        atlas: {
          dark: '#000000',
          panel: '#070709',
          card: '#0c0c0f',
          neonPink: '#4fb3bf',
          neonCyan: '#4fb3bf',
          neonGreen: '#5ec29b',
          neonYellow: '#d4b35f',
        },
        neon: {
          pink: '#4fb3bf',
          cyan: '#4fb3bf',
          green: '#5ec29b',
          yellow: '#d4b35f',
        }
      },
      fontFamily: {
        mono: ['"VT323"', 'monospace'],
        sans: ['system-ui', 'sans-serif'],
      },
      animation: {
        'pulse-neon': 'pulse-neon 2s cubic-bezier(0.4, 0, 0.6, 1) infinite',
      },
      keyframes: {
        'pulse-neon': {
          '0%, 100%': { boxShadow: '0 0 5px rgba(79, 179, 191, 0.4), 0 0 10px rgba(79, 179, 191, 0.2)' },
          '50%': { boxShadow: '0 0 16px rgba(79, 179, 191, 0.5), 0 0 24px rgba(79, 179, 191, 0.25)' },
        }
      }
    },
  },
  plugins: [],
}
