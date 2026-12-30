// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { SITE } from './src/consts.ts';

export default defineConfig({
  site: SITE.url,
  integrations: [
    starlight({
      title: 'hostctl',
      description: SITE.description,
      logo: {
        src: './src/assets/logo.svg',
        alt: 'hostctl',
      },
      favicon: '/favicon.svg',
      customCss: ['./src/styles/starlight.css'],
      social: [
        {
          icon: 'github',
          label: 'GitHub',
          href: SITE.github,
        },
      ],
      editLink: {
        baseUrl: `${SITE.github}/edit/main/website/src/content/docs/`,
      },
      disable404Route: true,
      components: {
        Head: './src/components/starlight/Head.astro',
        SiteTitle: './src/components/starlight/SiteTitle.astro',
      },
      sidebar: [
        {
          label: 'Getting started',
          items: [
            { label: 'Overview', link: '/docs/' },
            { label: 'Installation', slug: 'docs/getting-started/installation' },
            { label: 'Quick start', slug: 'docs/getting-started/quick-start' },
            { label: 'Core concepts', slug: 'docs/getting-started/concepts' },
          ],
        },
        {
          label: 'Guides',
          items: [
            { label: 'Static sites', slug: 'docs/guides/static-sites' },
            { label: 'Web services', slug: 'docs/guides/web-services' },
            { label: 'Routing and TLS', slug: 'docs/guides/routing-and-tls' },
            { label: 'Networks', slug: 'docs/guides/networks' },
            { label: 'Databases and backups', slug: 'docs/guides/databases' },
            { label: 'CI/CD deploys', slug: 'docs/guides/ci-cd' },
            { label: 'Web UI', slug: 'docs/guides/web-ui' },
            { label: 'Mail server', slug: 'docs/guides/mail-server' },
            { label: 'Extensions', slug: 'docs/guides/extensions' },
          ],
        },
        {
          label: 'Reference',
          items: [
            { label: 'CLI reference', slug: 'docs/reference/cli' },
            { label: 'Manifest schemas', slug: 'docs/reference/manifests' },
            { label: 'HTTP API', slug: 'docs/reference/http-api' },
            { label: 'Architecture', slug: 'docs/reference/architecture' },
            { label: 'Troubleshooting', slug: 'docs/reference/troubleshooting' },
          ],
        },
      ],
    }),
  ],
});
