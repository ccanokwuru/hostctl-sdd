import rss from '@astrojs/rss';
import { SITE } from '../consts';
import { getSortedPosts, postPath } from '../lib/blog';

export async function GET(context) {
  const posts = await getSortedPosts();
  return rss({
    title: 'hostctl blog',
    description:
      'Engineering notes from hostctl: socket-activated control planes, bounded Caddy routing, and running a real stack on a 1 GB Linux VPS.',
    site: context.site ?? SITE.url,
    items: posts.map((post) => ({
      title: post.data.title,
      description: post.data.description,
      pubDate: post.data.pubDate,
      link: postPath(post),
      categories: post.data.tags,
      author: post.data.author,
    })),
    customData: '<language>en-us</language>',
  });
}
